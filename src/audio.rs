//! Saída de som Bluetooth (A2DP) através do virtual_oss(8).
//!
//! O virtual_oss recebe `-P /dev/bluetooth/<alias>` (nome tratado pelo backend
//! Bluetooth do próprio virtual_oss, que resolve o alias em /etc/bluetooth/hosts;
//! não existe como ficheiro em /dev) e expõe um dispositivo OSS
//! virtual (/dev/dsp.bt) para o PulseAudio/PipeWire e aplicações OSS.
//! Requer: ligação ACL aberta, sdpd e hcsecd ativos, módulos ng_btsocket e cuse carregados.
//!
//! Ordem de arranque (importa): sdpd -> cuse -> ACL OPEN -> virtual_oss -> PulseAudio.

use crate::bluetooth::{self, ensure_acl_open, valid_adapter, valid_address};
use crate::system;
use std::process::Command;

/// Nome do dispositivo virtual. Usar "dsp.bt" evita conflitos com o /dev/dsp do kernel
/// já aberto pelo PulseAudio/PipeWire.
pub const DSP_DEVICE: &str = "dsp.bt";

/// Nome da saída virtual registada no PulseAudio/PipeWire (a que o utilizador vê
/// e que é a saída padrão). É um sink virtual por cima do sink OSS, para que o
/// volume seja aplicado por software e não no mixer do hardware (colunas).
const SINK_NAME: &str = "bsdbt_out";

/// Sink OSS "cru" (module-oss sobre /dev/dsp.bt). Não é usado diretamente.
const OSS_SINK_NAME: &str = "bsdbt_oss";

/// Prefixo comum, usado para descarregar todos os módulos desta aplicação.
const SINK_PREFIX: &str = "bsdbt_";

const START_SCRIPT: &str = r#"
addr="$1"; dev="$2"; alias="$3"; node="$4"
hosts=/etc/bluetooth/hosts
pattern="^[^ ]*virtual_os[s] .*/bluetooth/$alias([[:space:]]|$)"
anyvo='^[^ ]*virtual_os[s] .*/bluetooth/'

vo=""
for p in /usr/sbin/virtual_oss /usr/local/sbin/virtual_oss; do
    if [ -x "$p" ]; then vo="$p"; break; fi
done
if [ -z "$vo" ]; then
    echo "virtual_oss não encontrado." >&2
    exit 1
fi

# 1. sdpd (necessário para negociar o A2DP)
/usr/sbin/service sdpd onestatus >/dev/null 2>&1 \
    || /usr/sbin/service sdpd onestart >/dev/null 2>&1 \
    || { echo "Não foi possível iniciar o sdpd." >&2; exit 1; }

# 2. cuse
/sbin/kldstat -q -m cuse || /sbin/kldload cuse \
    || { echo "Não foi possível carregar o módulo cuse." >&2; exit 1; }

# 3. alias no /etc/bluetooth/hosts (associado ao mesmo endereço)
if ! awk -v addr="$addr" -v a="$alias" '
    { sub(/#.*/, "") }
    tolower($1) == addr { for (i = 2; i <= NF; i++) if ($i == a) f = 1 }
    END { exit !f }
' "$hosts" 2>/dev/null; then
    if awk -v addr="$addr" -v a="$alias" '
        { sub(/#.*/, "") }
        NF >= 2 && tolower($1) != addr { for (i = 2; i <= NF; i++) if (tolower($i) == tolower(a)) f = 1 }
        END { exit !f }
    ' "$hosts" 2>/dev/null; then
        echo "Alias '$alias' já está associado a outro endereço em $hosts." >&2
        exit 1
    fi
    # Garante que a última linha termina em newline, senão o alias seria colado a ela.
    if [ -s "$hosts" ] && [ -n "$(tail -c 1 "$hosts")" ]; then
        echo >> "$hosts"
    fi
    printf '%s\t%s\n' "$addr" "$alias" >> "$hosts" \
        || { echo "Não foi possível escrever em $hosts." >&2; exit 1; }
fi

# 4. Ligação ACL tem de estar OPEN antes de lançar o virtual_oss.
#    O hccontrol mostra o nome do host (resolvido pelo /etc/bluetooth/hosts) em vez do
#    endereço, por isso comparamos com o endereço e com todos os nomes associados a ele.
if [ -z "$node" ]; then
    node=$(/usr/sbin/ngctl list 2>/dev/null | awk '{
        name = ""; kind = "";
        for (i = 1; i < NF; i++) {
            if ($i == "Name:") name = $(i + 1);
            else if ($i == "Type:") kind = $(i + 1);
        }
        if (kind == "hci" && name != "") { print name; exit }
    }')
fi
if [ -z "$node" ]; then
    echo "Nenhum adaptador Bluetooth (nó HCI) encontrado." >&2
    exit 1
fi

names="$addr $(awk -v a="$addr" '!/^[[:space:]]*#/ && tolower($1) == a { for (i = 2; i <= NF; i++) print $i }' "$hosts" 2>/dev/null | tr '\n' ' ')"

acl_open() {
    /usr/sbin/hccontrol -n "$node" read_connection_list 2>/dev/null | awk -v names="$names" '
        BEGIN { n = split(names, a, " "); for (i = 1; i <= n; i++) ok[tolower(a[i])] = 1 }
        NF >= 9 && $3 == "ACL" && $NF == "OPEN" && (tolower($1) in ok) { f = 1 }
        END { exit !f }'
}

# Cifragem ligada no adaptador (os auriculares recusam o A2DP numa ACL "Encrypt NONE").
# Só afeta ligações criadas a seguir: uma ACL já aberta antes disto tem de ser refeita.
/usr/sbin/hccontrol -n "$node" write_encryption_mode 1 >/dev/null 2>&1

# Se a ligação caiu, refazê-la aqui (o mesmo que o "Emparelhar e ligar" faz),
# em vez de exigir que o utilizador volte a emparelhar.
if ! acl_open; then
    /usr/sbin/service hcsecd onestatus >/dev/null 2>&1 \
        || /usr/sbin/service hcsecd onestart >/dev/null 2>&1
    /usr/sbin/hccontrol -n "$node" write_authentication_enable 1 >/dev/null 2>&1
    /usr/sbin/hccontrol -n "$node" create_connection "$addr" 0xCC18 2 0 0 1 >/dev/null 2>&1
fi

tries=0
until acl_open; do
    tries=$((tries + 1))
    if [ "$tries" -ge 15 ]; then
        echo "Não foi possível abrir a ligação ACL aos auriculares (estão ligados, em alcance e em modo de emparelhamento? Se não resultar, use Emparelhar e ligar)." >&2
        exit 1
    fi
    sleep 1
done

# 5. Terminar qualquer virtual_oss anterior (pode estar agarrado a uma ligação antiga)
#    e esperar que o CUSE liberte o nome /dev/$dev.
/bin/pkill -f "$anyvo" >/dev/null 2>&1
tries=0
while /bin/pgrep -f "$anyvo" >/dev/null 2>&1 || [ -e "/dev/$dev" ]; do
    tries=$((tries + 1))
    if [ "$tries" -eq 15 ]; then /bin/pkill -9 -f "$anyvo" >/dev/null 2>&1; fi
    if [ "$tries" -ge 40 ]; then
        echo "Não foi possível libertar /dev/$dev (há outro processo, como o mpv, que o mantém aberto?)." >&2
        exit 1
    fi
    sleep 0.2
done

# 6. Lançar o virtual_oss
#    /dev/bluetooth/<alias> NÃO é um nó real de /dev: é um nome que o próprio
#    virtual_oss (backend Bluetooth interno) interpreta, resolvendo o alias via
#    /etc/bluetooth/hosts. Por isso não se testa a sua existência com [ -e ].
#    Se o alias ou a ligação estiverem errados, o virtual_oss falha e o erro
#    dele é mostrado abaixo.

set --  -S -C 2 -c 2 -r 48000 -b 16 -s 768 -R /dev/null \
    -P "/dev/bluetooth/$alias" -d "$dev" -B

log=$(mktemp /tmp/bsdbt-vo.XXXXXX) || exit 1
if ! "$vo" "$@" >"$log" 2>&1; then
    echo "virtual_oss falhou: $(cat "$log")" >&2
    echo "Comando: $vo $*" >&2
    rm -f "$log"
    exit 1
fi
rm -f "$log"

sleep 2

if /bin/pgrep -f "$pattern" >/dev/null 2>&1 && [ -e "/dev/$dev" ]; then
    chmod 0666 "/dev/$dev" 2>/dev/null || true
    echo "Áudio Bluetooth ativo em /dev/$dev."
else
    echo "O virtual_oss terminou de imediato (ligação A2DP recusada?). Comando: $vo $*" >&2
    exit 1
fi
"#;

/// Executa `pactl` sem deixar a mensagem de erro ir para o terminal da aplicação
/// (ex.: "Failure: Invalid argument" ao mover streams que não aceitam ser movidos).
/// Com `BSDBT_DEBUG` definido, o erro é mostrado com o comando que o causou.
/// Devolve `true` se o comando terminou com sucesso.
fn pactl(args: &[&str]) -> bool {
    match Command::new("pactl").args(args).output() {
        Ok(out) if out.status.success() => true,
        Ok(out) => {
            if std::env::var_os("BSDBT_DEBUG").is_some() {
                eprintln!(
                    "pactl {}: {}",
                    args.join(" "),
                    String::from_utf8_lossy(&out.stderr).trim()
                );
            }
            false
        }
        Err(_) => false,
    }
}

/// Garante que existe um servidor PulseAudio/PipeWire ativo na sessão do utilizador.
fn ensure_pulse_server() {
    let running = Command::new("pactl")
        .arg("info")
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false);
    if !running {
        let _ = Command::new("pulseaudio").arg("--start").status();
    }
}

/// Regista o /dev/dsp.bt no PulseAudio/PipeWire e define-o como saída padrão.
/// Devolve um erro descritivo se algum passo falhar (em vez de falhar em silêncio).
/// Se falhar a meio, remove os módulos já carregados para não deixar órfãos.
fn pulse_attach_bluetooth() -> Result<(), String> {
    let result = pulse_attach_inner();
    if result.is_err() {
        pulse_detach_bluetooth();
    }
    result
}

fn pulse_attach_inner() -> Result<(), String> {
    ensure_pulse_server();

    // Limpa eventual módulo anterior órfão antes de carregar
    pulse_detach_bluetooth();

    let dev_arg = format!("device=/dev/{}", DSP_DEVICE);
    let oss_sink_arg = format!("sink_name={}", OSS_SINK_NAME);
    let master_arg = format!("master={}", OSS_SINK_NAME);
    let sink_arg = format!("sink_name={}", SINK_NAME);

    let output = Command::new("pactl")
        .args([
            "load-module",
            "module-oss",
            &dev_arg,
            &oss_sink_arg,
            "record=0",
        ])
        .output()
        .map_err(|e| format!("Não foi possível executar o pactl: {e}"))?;

    if !output.status.success() {
        let err = String::from_utf8_lossy(&output.stderr);
        return Err(format!(
            "pactl load-module module-oss falhou: {}",
            err.trim()
        ));
    }

    // Sink virtual por cima do OSS: tem volume por software, por isso as teclas
    // de volume atuam nos auriculares e não no mixer das colunas.
    let output = Command::new("pactl")
        .args([
            "load-module",
            "module-remap-sink",
            &sink_arg,
            &master_arg,
            "remix=no",
            "sink_properties=device.description=Bluetooth",
        ])
        .output()
        .map_err(|e| format!("Não foi possível executar o pactl: {e}"))?;

    if !output.status.success() {
        let err = String::from_utf8_lossy(&output.stderr);
        return Err(format!(
            "pactl load-module module-remap-sink falhou: {}",
            err.trim()
        ));
    }

    // Define o sink Bluetooth como default do PulseAudio e verifica que ficou.
    if let Err(e) = ensure_default_sink(SINK_NAME) {
        return Err(format!("Não foi possível definir o sink Bluetooth como padrão: {e}"));
    }

    // Garante que o sink não fica suspenso (caso contrário o áudio não sai).
    pactl(&["suspend-sink", SINK_NAME, "0"]);

    // Garante que o sink não está mute e tem volume audível.
    pactl(&["set-sink-mute", SINK_NAME, "0"]);
    pactl(&["set-sink-volume", SINK_NAME, "50%"]);

    // Move TODOS os sink-inputs existentes para o novo sink, forçando o
    // som a sair pelos auriculares Bluetooth (Parole, Exaile, etc.).
    move_sink_inputs_to(SINK_NAME);

    Ok(())
}

/// Define `sink` como default sink do PulseAudio e confirma que ficou.
/// Tenta até 3 vezes porque o PulseAudio pode demorar a registar o novo sink.
fn ensure_default_sink(sink: &str) -> Result<(), String> {
    for _ in 0..3 {
        if !pactl(&["set-default-sink", sink]) {
            continue;
        }
        // Confirma que o default sink é mesmo o que pedimos.
        if let Ok(out) = Command::new("pactl")
            .args(["info"])
            .output()
        {
            let info = String::from_utf8_lossy(&out.stdout);
            if info.lines().any(|line| {
                line.starts_with("Default Sink:") && line.contains(sink)
            }) {
                return Ok(());
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(300));
    }
    Err(format!("o sink '{sink}' não está definido como default no PulseAudio"))
}

/// Move todos os sink-inputs existentes para o sink de destino. Usado para
/// obrigar o áudio do sistema a sair pelo dispositivo Bluetooth (ou por outro
/// sink escolhido pelo utilizador).
fn move_sink_inputs_to(sink: &str) {
    if let Ok(out) = Command::new("pactl")
        .args(["list", "short", "sink-inputs"])
        .output()
    {
        let stdout = String::from_utf8_lossy(&out.stdout);
        for line in stdout.lines() {
            if let Some(id) = line.split_whitespace().next() {
                pactl(&["move-sink-input", id, sink]);
            }
        }
    }
}

/// Põe o PulseAudio na saída por omissão do sistema (`hw.snd.default_unit`, marcada
/// `default` em /dev/sndstat) e move para lá os streams ativos, para o som voltar
/// de forma garantida às colunas depois de o sink Bluetooth desaparecer.
fn pulse_restore_speakers() {
    let default_unit = std::fs::read_to_string("/dev/sndstat")
        .ok()
        .and_then(|text| crate::sound::parse_sndstat(&text).1);
    let Some(unit) = default_unit else {
        return;
    };
    let sink = format!("oss_output.dsp{unit}");
    let exists = Command::new("pactl")
        .args(["list", "short", "sinks"])
        .output()
        .map(|out| {
            String::from_utf8_lossy(&out.stdout)
                .lines()
                .any(|line| line.split_whitespace().nth(1) == Some(sink.as_str()))
        })
        .unwrap_or(false);
    if !exists {
        return;
    }
    pactl(&["set-default-sink", &sink]);
    move_sink_inputs_to(&sink);
}

/// Remove o dispositivo Bluetooth do PulseAudio/PipeWire (devolve o som às colunas).
pub(crate) fn pulse_detach_bluetooth() {
    if let Ok(output) = Command::new("pactl")
        .args(["list", "short", "modules"])
        .output()
    {
        let stdout = String::from_utf8_lossy(&output.stdout);
        // Ordem inversa de id: o sink virtual (carregado depois) sai antes do OSS.
        let mut ids: Vec<u32> = stdout
            .lines()
            .filter(|line| line.contains(SINK_PREFIX))
            .filter_map(|line| line.split_whitespace().next()?.parse().ok())
            .collect();
        ids.sort_unstable_by(|a, b| b.cmp(a));
        for id in ids {
            pactl(&["unload-module", &id.to_string()]);
        }
    }
}

pub fn start(adapter: Option<&str>, address: &str) -> Result<String, String> {
    if let Some(adapter) = adapter {
        if !valid_adapter(adapter) {
            return Err("Nome de adaptador inválido.".to_string());
        }
    }
    if !valid_address(address) {
        return Err("Endereço Bluetooth inválido.".to_string());
    }

    let address = address.to_ascii_lowercase();
    let alias = bluetooth::alias_for_address(&address);

    // Reconexão automática: se a ACL não estiver aberta (ex.: após "Desligar ACL"),
    // tenta reabri-la antes de lançar o virtual_oss, sem exigir reemparelhar.
    if let Some(adapter) = adapter.filter(|a| !a.is_empty()) {
        if let Err(e) = ensure_acl_open(adapter, &address) {
            return Err(format!("Não foi possível estabelecer a ligação ACL: {e}"));
        }
    }

    let mut res = system::run_script_privileged(
        START_SCRIPT,
        &[
            address.as_str(),
            DSP_DEVICE,
            alias.as_str(),
            adapter.unwrap_or(""),
        ],
    )
    .map(|output| output.trim().to_string())?;

    // O virtual_oss está ativo; um erro no PulseAudio não invalida o /dev/dsp.bt,
    // mas é comunicado para a interface não dizer "ativo" quando não há som.
    if let Err(e) = pulse_attach_bluetooth() {
        res.push_str(&format!(
            "\nAviso: o /dev/{} existe, mas não foi registado no PulseAudio: {}",
            DSP_DEVICE, e
        ));
    } else {
        res.push_str(&format!(
            "\nDispositivo OSS em uso: /dev/{} (sink PulseAudio: {})",
            DSP_DEVICE, SINK_NAME
        ));
    }

    // Validação não-bloqueante: o sink Bluetooth tem de existir e não estar
    // suspenso. Não toca em /dev/dsp.bt de forma síncrona para não travar a UI
    // se o dispositivo OSS não aceitar escrita imediata.
    if let Err(e) = validate_bluetooth_audio() {
        res.push_str(&format!(
            "\nAviso: o áudio Bluetooth pode não estar a sair pelos auriculares: {}",
            e
        ));
    }

    Ok(res)
}

/// Verifica que o sink Bluetooth existe e não está suspenso, e que o
/// dispositivo OSS /dev/dsp.bt existe. Não faz escrita síncrona no dispositivo
/// (evita bloquear a UI se o virtual_oss ainda não estiver pronto).
fn validate_bluetooth_audio() -> Result<(), String> {
    // 1. O sink tem de existir e não estar suspenso.
    let out = Command::new("pactl")
        .args(["list", "short", "sinks"])
        .output()
        .map_err(|e| format!("Não foi possível executar o pactl: {e}"))?;
    let stdout = String::from_utf8_lossy(&out.stdout);
    let sink_active = stdout.lines().any(|line| {
        line.contains(SINK_NAME) && !line.contains("SUSPENDED")
    });
    if !sink_active {
        return Err(format!(
            "o sink '{SINK_NAME}' não existe ou está suspenso no PulseAudio"
        ));
    }

    // 2. O dispositivo OSS tem de existir.
    let dsp_path = format!("/dev/{}", DSP_DEVICE);
    if !std::path::Path::new(&dsp_path).exists() {
        return Err(format!("o dispositivo {dsp_path} não existe"));
    }

    Ok(())
}

const STOP_SCRIPT: &str = r#"
alias="$1"; dev="$2"
pattern="^[^ ]*virtual_os[s] .*/bluetooth/$alias([[:space:]]|$)"
if /bin/pkill -f "$pattern" >/dev/null 2>&1; then
    # Espera que o CUSE liberte o /dev/$dev para que o próximo arranque não falhe
    tries=0
    while [ -e "/dev/$dev" ] && [ "$tries" -lt 25 ]; do
        tries=$((tries + 1))
        sleep 0.2
    done
    echo "Áudio Bluetooth parado."
else
    echo "Nenhuma sessão de áudio Bluetooth ativa para $alias."
fi
"#;

pub fn stop(address: &str) -> Result<String, String> {
    if !valid_address(address) {
        return Err("Endereço Bluetooth inválido.".to_string());
    }
    // Descarrega primeiro do PulseAudio para libertar o /dev/dsp.bt antes de matar o virtual_oss
    pulse_detach_bluetooth();
    pulse_restore_speakers();

    let address = address.to_ascii_lowercase();
    let alias = bluetooth::alias_for_address(&address);
    system::run_script_privileged(STOP_SCRIPT, &[alias.as_str(), DSP_DEVICE])
        .map(|output| output.trim().to_string())
}

const STOP_ALL_SCRIPT: &str = r#"
node="$1"
/bin/pkill -f '^[^ ]*virtual_os[s] .*/bluetooth/' >/dev/null 2>&1
if [ -n "$node" ]; then
    /usr/sbin/hccontrol -n "$node" read_connection_list 2>/dev/null \
        | awk 'NF >= 9 && $3 == "ACL" && $NF == "OPEN" { print $2 }' \
        | while read -r h; do
            /usr/sbin/hccontrol -n "$node" disconnect "$h" >/dev/null 2>&1
        done
fi
echo "Áudio Bluetooth e ligações terminados."
exit 0
"#;

pub fn stop_all(adapter: Option<&str>) -> Result<String, String> {
    let adapter = adapter.unwrap_or("");
    if !adapter.is_empty() && !valid_adapter(adapter) {
        return Err("Nome de adaptador inválido.".to_string());
    }
    pulse_detach_bluetooth();
    pulse_restore_speakers();

    system::run_script_privileged(STOP_ALL_SCRIPT, &[adapter])
        .map(|output| output.trim().to_string())
}