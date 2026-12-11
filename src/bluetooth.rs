//! Camada Bluetooth sobre as ferramentas netgraph do FreeBSD
//! (ngctl, hccontrol) e os ficheiros /etc/bluetooth/{hosts,hcsecd.conf}.

use std::collections::HashMap;
use std::fs;

use crate::device::BluetoothDevice;
use crate::system;

const HOSTS_FILE: &str = "/etc/bluetooth/hosts";
const DEFAULT_PIN: &str = "0000";
const NAME_MARKER: &str = "@@NAME ";

type HostEntry = (String, Vec<String>);

const SCAN_SCRIPT: &str = r#"
node="$1"
out=$(/usr/sbin/hccontrol -n "$node" inquiry 2>&1) || { printf '%s\n' "$out" >&2; exit 1; }
printf '%s\n' "$out"
printf '%s\n' "$out" | sed -n 's/^[[:space:]]*BD_ADDR:[[:space:]]*//p' | sort -u | while read -r a; do
    printf '@@NAME %s\n' "$a"
    /usr/sbin/hccontrol -n "$node" remote_name_request "$a" 2>/dev/null
done
exit 0
"#;

const CONNECTIONS_SCRIPT: &str = r#"
node="$1"
out=$(/usr/sbin/hccontrol -n "$node" read_connection_list 2>&1) || { printf '%s\n' "$out" >&2; exit 1; }
printf '%s\n' "$out"
printf '%s\n' "$out" | awk 'NF >= 9 && $3 == "ACL" && $NF == "OPEN" { print $1 }' | while read -r a; do
    printf '@@NAME %s\n' "$a"
    /usr/sbin/hccontrol -n "$node" remote_name_request "$a" 2>/dev/null
done
exit 0
"#;

const PAIR_SCRIPT: &str = r#"
node="$1"; addr="$2"; alias="$3"; name="$4"; pin="$5"
conf=/etc/bluetooth/hcsecd.conf
restart=0

fail() {
    echo "Passo '$1' falhou${2:+: $2}" >&2
    exit 1
}

hc() {
    hc_out=$(/usr/sbin/hccontrol -n "$node" "$@" 2>&1) || return 1
    case "$hc_out" in
        *"Could not execute"*|*"Invalid argument"*) return 1 ;;
    esac
    return 0
}

is_open() {
    /usr/sbin/hccontrol -n "$node" read_connection_list 2>/dev/null \
        | awk -v a="$addr" -v b="$alias" \
            'NF >= 9 && $3 == "ACL" && $NF == "OPEN" && (tolower($1) == a || (b != "" && $1 == b)) { f = 1 } END { exit !f }'
}

[ -f "$conf" ] || fail "hcsecd.conf" "$conf inexistente (copie /usr/share/examples/bluetooth/hcsecd.conf)"

if ! awk -v a="$addr" '
    { sub(/#.*/, "") }
    {
        for (i = 1; i < NF; i++) {
            if (tolower($i) == "bdaddr") {
                v = tolower($(i + 1))
                sub(/;$/, "", v)
                if (v == a) f = 1
            }
        }
    }
    END { exit !f }
' "$conf"; then
    printf '\ndevice {\n\tbdaddr\t%s;\n\tname\t"%s";\n\tkey\tnokey;\n\tpin\t"%s";\n}\n' \
        "$addr" "$name" "$pin" >> "$conf" || fail "escrever hcsecd.conf"
    restart=1
fi

if [ "$restart" -eq 1 ]; then
    /usr/sbin/service hcsecd onerestart >/dev/null 2>&1 || fail "reiniciar hcsecd"
else
    /usr/sbin/service hcsecd onestatus >/dev/null 2>&1 \
        || /usr/sbin/service hcsecd onestart >/dev/null 2>&1 \
        || fail "iniciar hcsecd"
fi

hc write_authentication_enable 1 || fail "write_authentication_enable" "$hc_out"
# Sem cifragem a ligação fica "Encrypt NONE" e muitos auriculares recusam o A2DP (AVDTP).
hc write_encryption_mode 1 || fail "write_encryption_mode" "$hc_out"

if is_open; then
    echo "OPEN (ligação já existente)"
    exit 0
fi

hc create_connection "$addr" 0xCC18 2 0 0 1 || fail "create_connection" "$hc_out"

i=0
while [ "$i" -lt 15 ]; do
    if is_open; then
        echo "OPEN"
        exit 0
    fi
    i=$((i + 1))
    sleep 1
done

fail "esperar pela ligação" "não ficou aberta em 15 s (PIN incorreto, dispositivo fora do modo de emparelhamento ou fora de alcance)"
"#;

pub(crate) fn valid_adapter(adapter: &str) -> bool {
    !adapter.is_empty()
        && adapter
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

pub(crate) fn valid_address(address: &str) -> bool {
    address.len() == 17
        && address.split(':').count() == 6
        && address
            .split(':')
            .all(|part| part.len() == 2 && part.chars().all(|c| c.is_ascii_hexdigit()))
}

fn sanitize_name(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, ' ' | '_' | '-' | '.') {
                c
            } else {
                '_'
            }
        })
        .take(32)
        .collect();
    let cleaned = cleaned.trim().to_string();
    if cleaned.is_empty() {
        "Dispositivo".to_string()
    } else {
        cleaned
    }
}

fn configured_pin(config_pin: Option<&str>) -> Result<String, String> {
    let pin = if let Some(p) = config_pin {
        p.to_string()
    } else if let Ok(p) = std::env::var("BSDBT_PIN") {
        p
    } else {
        DEFAULT_PIN.to_string()
    };
    if (1..=16).contains(&pin.len()) && pin.chars().all(|c| c.is_ascii_digit()) {
        Ok(pin)
    } else {
        Err("PIN inválido (1 a 16 dígitos).".to_string())
    }
}

fn parse_hosts(content: &str) -> Vec<HostEntry> {
    content
        .lines()
        .filter_map(|line| {
            let line = line.split('#').next().unwrap_or("");
            let mut fields = line.split_whitespace();
            let mac = fields.next()?;
            if !valid_address(mac) {
                return None;
            }
            Some((mac.to_ascii_lowercase(), fields.map(String::from).collect::<Vec<_>>()))
        })
        .collect()
}

fn read_hosts() -> Vec<HostEntry> {
    fs::read_to_string(HOSTS_FILE)
        .map(|content| parse_hosts(&content))
        .unwrap_or_default()
}

fn resolve_address(hosts: &[HostEntry], token: &str) -> Option<String> {
    if valid_address(token) {
        return Some(token.to_ascii_lowercase());
    }
    hosts
        .iter()
        .find(|(_, aliases)| aliases.iter().any(|alias| alias == token))
        .map(|(mac, _)| mac.clone())
}

fn alias_for(hosts: &[HostEntry], address: &str) -> Option<String> {
    hosts
        .iter()
        .find(|(mac, _)| mac.eq_ignore_ascii_case(address))
        .and_then(|(_, aliases)| aliases.first().cloned())
}

const MAX_AUDIO_ALIAS: usize = 6;

pub fn alias_for_address(address: &str) -> String {
    let address = address.to_ascii_lowercase();
    let hosts = read_hosts();
    let existing = hosts
        .iter()
        .filter(|(mac, _)| *mac == address)
        .flat_map(|(_, aliases)| aliases)
        .find(|alias| {
            alias.len() <= MAX_AUDIO_ALIAS && alias.chars().all(|c| c.is_ascii_alphanumeric())
        })
        .cloned();
    if let Some(alias) = existing {
        return alias;
    }

    let alias_taken = |name: &str| {
        hosts.iter().any(|(mac, aliases)| {
            *mac != address && aliases.iter().any(|a| a.eq_ignore_ascii_case(name))
        })
    };

    let compact = address.replace(':', "");
    let tail = compact.get(compact.len().saturating_sub(4)..).unwrap_or("");
    let candidate = format!("bt{}", tail);
    if !alias_taken(&candidate) {
        return candidate;
    }

    let short_tail = compact.get(compact.len().saturating_sub(3)..).unwrap_or("");
    for n in 0u8..=255 {
        let alt = format!("b{:02x}{}", n, short_tail);
        if !alias_taken(&alt) {
            return alt;
        }
    }

    format!("bt{}", compact)
}


fn friendly_name(token: &str, address: &str) -> String {
    if token.eq_ignore_ascii_case(address) {
        address.to_string()
    } else {
        token.replace('_', " ")
    }
}

fn parse_adapters(output: &str) -> Vec<String> {
    output
        .lines()
        .filter_map(|line| {
            let mut tokens = line.split_whitespace();
            let mut name = None;
            let mut kind = None;
            while let Some(token) = tokens.next() {
                match token {
                    "Name:" => name = tokens.next(),
                    "Type:" => kind = tokens.next(),
                    _ => {}
                }
            }
            if kind == Some("hci") {
                name.map(String::from)
            } else {
                None
            }
        })
        .collect()
}

fn before_markers(output: &str) -> Vec<&str> {
    output
        .lines()
        .take_while(|line| !line.trim().starts_with(NAME_MARKER))
        .collect()
}

fn marked_names(output: &str) -> HashMap<String, String> {
    let mut names = HashMap::new();
    let mut current: Option<String> = None;
    for line in output.lines() {
        let line = line.trim();
        if let Some(token) = line.strip_prefix(NAME_MARKER) {
            current = Some(token.trim().to_string());
            continue;
        }
        if let (Some(token), Some(name)) = (&current, line.strip_prefix("Name:")) {
            let name = name.trim();
            if !name.is_empty() {
                names.insert(token.clone(), name.to_string());
            }
        }
    }
    names
}

fn parse_inquiry_tokens(output: &str) -> Vec<String> {
    before_markers(output)
        .into_iter()
        .filter_map(|line| line.trim().strip_prefix("BD_ADDR:"))
        .map(|address| address.trim().to_string())
        .filter(|address| !address.is_empty())
        .collect()
}

const LIST_ADAPTERS_SCRIPT: &str = r#"
/usr/sbin/ngctl list
"#;

pub fn list_adapters() -> Result<Vec<String>, String> {
    let output = system::run_script_privileged(LIST_ADAPTERS_SCRIPT, &[])?;
    Ok(parse_adapters(&output))
}

pub fn scan_devices(adapter: &str) -> Result<Vec<BluetoothDevice>, String> {
    if !valid_adapter(adapter) {
        return Err("Nome de adaptador inválido.".to_string());
    }
    let output = system::run_script_privileged(SCAN_SCRIPT, &[adapter])?;
    let hosts = read_hosts();
    let names = marked_names(&output);
    let mut devices: Vec<BluetoothDevice> = Vec::new();
    for token in parse_inquiry_tokens(&output) {
        let Some(address) = resolve_address(&hosts, &token) else { continue; };
        if devices.iter().any(|device| device.address == address) { continue; }
        let name = names.get(&token).cloned().unwrap_or_else(|| friendly_name(&token, &address));
        devices.push(BluetoothDevice::new(name, address));
    }
    Ok(devices)
}

pub fn list_connected_devices(adapter: &str) -> Result<Vec<BluetoothDevice>, String> {
    if !valid_adapter(adapter) {
        return Err("Nome de adaptador inválido.".to_string());
    }
    let output = system::run_script_privileged(CONNECTIONS_SCRIPT, &[adapter])?;
    let hosts = read_hosts();
    let names = marked_names(&output);
    let mut devices: Vec<BluetoothDevice> = Vec::new();
    for line in before_markers(&output) {
        let fields: Vec<&str> = line.split_whitespace().collect();
        if fields.len() < 9 || fields[2] != "ACL" || fields.last() != Some(&"OPEN") { continue; }
        let token = fields[0];
        let Some(address) = resolve_address(&hosts, token) else { continue; };
        if devices.iter().any(|device| device.address == address) { continue; }
        let name = names.get(token).cloned().unwrap_or_else(|| friendly_name(token, &address));
        devices.push(BluetoothDevice::new(name, address).with_connected(true));
    }
    Ok(devices)
}

pub fn pair_device(
    adapter: &str,
    address: &str,
    name: &str,
    config_pin: Option<&str>,
) -> Result<String, String> {
    if !valid_adapter(adapter) {
        return Err("Nome de adaptador inválido.".to_string());
    }
    if !valid_address(address) {
        return Err("Endereço Bluetooth inválido.".to_string());
    }
    let address = address.to_ascii_lowercase();
    let alias = alias_for(&read_hosts(), &address).unwrap_or_default();
    let name = sanitize_name(name);
    let pin = configured_pin(config_pin)?;
    system::run_script_privileged(
        PAIR_SCRIPT,
        &[adapter, address.as_str(), alias.as_str(), name.as_str(), pin.as_str()],
    )
    .map_err(|e| format!("Erro ao emparelhar: {}", e))?;
    Ok(format!("Ligação ACL aberta com {}.", address))
}

/// Nomes pelos quais o `hccontrol` pode apresentar o dispositivo: o endereço e
/// todos os aliases de /etc/bluetooth/hosts (o hccontrol mostra o nome do host
/// em vez do endereço quando existe entrada).
fn address_names(address: &str) -> Vec<String> {
    let address = address.to_ascii_lowercase();
    let aliases = read_hosts()
        .into_iter()
        .filter(|(mac, _)| *mac == address)
        .flat_map(|(_, aliases)| aliases)
        .map(|alias| alias.to_ascii_lowercase());
    std::iter::once(address.clone()).chain(aliases).collect()
}

/// `hccontrol disconnect` recebe o *handle* da ligação (não o endereço), por
/// isso é preciso procurá-lo primeiro em `read_connection_list` (coluna 2).
const DISCONNECT_SCRIPT: &str = r#"
node="$1"; names="$2"
handle=$(/usr/sbin/hccontrol -n "$node" read_connection_list 2>/dev/null | awk -v names="$names" '
    BEGIN { n = split(names, a, " "); for (i = 1; i <= n; i++) ok[tolower(a[i])] = 1 }
    NF >= 9 && $3 == "ACL" && $NF == "OPEN" && (tolower($1) in ok) { print $2; exit }')
if [ -z "$handle" ]; then
    echo "NONE"
    exit 0
fi
out=$(/usr/sbin/hccontrol -n "$node" disconnect "$handle" 2>&1) || { printf '%s\n' "$out" >&2; exit 1; }
case "$out" in
    *"Could not execute"*|*"Invalid argument"*) printf '%s\n' "$out" >&2; exit 1 ;;
esac
echo "OK"
"#;

/// Desliga a ligação ACL de um dispositivo específico (`hccontrol disconnect <handle>`).
pub fn disconnect_device(adapter: &str, address: &str) -> Result<String, String> {
    if !valid_adapter(adapter) {
        return Err("Nome de adaptador inválido.".to_string());
    }
    if !valid_address(address) {
        return Err("Endereço Bluetooth inválido.".to_string());
    }
    let address = address.to_ascii_lowercase();
    let names = address_names(&address).join(" ");
    match system::run_script_privileged(DISCONNECT_SCRIPT, &[adapter, names.as_str()]) {
        Ok(output) if output.trim() == "NONE" => {
            Ok(format!("Não havia ligação ACL aberta para {address}."))
        }
        Ok(_) => Ok(format!("ACL de {address} terminada.")),
        Err(e) => Err(format!("Não foi possível terminar a ACL de {address}: {e}")),
    }
}

/// Elimina a chave de emparelhamento guardada pelo hcsecd (/var/db/hcsecd.keys).
/// O hcsecd só grava as chaves ao terminar, por isso pára-se primeiro, edita-se
/// o ficheiro (removendo o bloco `device { ... }` do endereço, com cópia .bak)
/// e volta a arrancar-se. A entrada em hcsecd.conf (nome/PIN) mantém-se.
const FORGET_KEY_SCRIPT: &str = r#"
addr="$1"
keys=/var/db/hcsecd.keys

/usr/sbin/service hcsecd onestop >/dev/null 2>&1

if [ -f "$keys" ]; then
    tmp=$(mktemp /tmp/bsdbt-keys.XXXXXX) || exit 1
    awk -v a="$addr" '
        function flush() {
            if (n > 0 && !drop) printf "%s", buf
            buf = ""; n = 0; drop = 0; inblk = 0
        }
        {
            l = $0; sub(/#.*/, "", l); t = tolower(l)
            if (!inblk && t ~ /device[ \t]*\{/) inblk = 1
            if (!inblk) { print $0; next }
            buf = buf $0 "\n"; n++
            if (index(t, a) > 0) drop = 1
            if (t ~ /\}/) flush()
        }
        END { drop = 0; if (inblk) flush() }
    ' "$keys" > "$tmp" || {
        rm -f "$tmp"
        /usr/sbin/service hcsecd onestart >/dev/null 2>&1
        echo "Falha ao processar $keys" >&2
        exit 1
    }
    if cp -p "$keys" "$keys.bak" && cat "$tmp" > "$keys"; then
        rm -f "$tmp"
    else
        rm -f "$tmp"
        /usr/sbin/service hcsecd onestart >/dev/null 2>&1
        echo "Não foi possível atualizar $keys" >&2
        exit 1
    fi
fi

/usr/sbin/service hcsecd onestart >/dev/null 2>&1 \
    || { echo "Não foi possível reiniciar o hcsecd." >&2; exit 1; }
echo "OK"
"#;

/// Esquece o emparelhamento do dispositivo (apaga a chave de ligação local).
/// Para voltar a ligar é preciso emparelhar de novo, com o dispositivo em
/// modo de emparelhamento.
pub fn forget_pairing(address: &str) -> Result<String, String> {
    if !valid_address(address) {
        return Err("Endereço Bluetooth inválido.".to_string());
    }
    let address = address.to_ascii_lowercase();
    system::run_script_privileged(FORGET_KEY_SCRIPT, &[address.as_str()])
        .map(|_| format!("Chave de emparelhamento de {address} eliminada."))
        .map_err(|e| format!("Não foi possível eliminar a chave de {address}: {e}"))
}

/// Verifica se a ligação ACL do dispositivo está aberta no adaptador dado.
pub fn acl_is_open(adapter: &str, address: &str) -> Result<bool, String> {
    if !valid_adapter(adapter) {
        return Err("Nome de adaptador inválido.".to_string());
    }
    if !valid_address(address) {
        return Err("Endereço Bluetooth inválido.".to_string());
    }
    let address = address.to_ascii_lowercase();
    let names = address_names(&address);

    let output = system::run_privileged(
        "/usr/sbin/hccontrol",
        &["-n", adapter, "read_connection_list"],
    )?;
    let open = output.lines().any(|line| {
        let fields: Vec<&str> = line.split_whitespace().collect();
        fields.len() >= 9
            && fields[2] == "ACL"
            && fields.last() == Some(&"OPEN")
            && names.iter().any(|n| fields[0].eq_ignore_ascii_case(n))
    });
    Ok(open)
}

/// Tenta (re)abrir a ligação ACL para o dispositivo, sem exigir reemparelhamento.
/// Útil quando a ACL caiu (ex.: após "Desligar ACL") e se quer só voltar a ligar o áudio.
pub fn ensure_acl_open(adapter: &str, address: &str) -> Result<(), String> {
    if acl_is_open(adapter, address)? {
        return Ok(());
    }
    let address = address.to_ascii_lowercase();
    let _ = system::run_privileged(
        "/usr/sbin/hccontrol",
        &["-n", adapter, "write_authentication_enable", "1"],
    );
    // A cifragem tem de estar ativa antes de criar a ligação (muitos auriculares
    // recusam o A2DP numa ACL sem cifragem).
    let _ = system::run_privileged(
        "/usr/sbin/hccontrol",
        &["-n", adapter, "write_encryption_mode", "1"],
    );
    let _ = system::run_privileged(
        "/usr/sbin/hccontrol",
        &[
            "-n",
            adapter,
            "create_connection",
            &address,
            "0xCC18",
            "2",
            "0",
            "0",
            "1",
        ],
    );
    // Espera até 15 s pela abertura da ACL.
    for _ in 0..15 {
        std::thread::sleep(std::time::Duration::from_secs(1));
        if acl_is_open(adapter, &address)? {
            return Ok(());
        }
    }
    Err(format!(
        "Não foi possível abrir a ligação ACL para {address} em 15 s."
    ))
}