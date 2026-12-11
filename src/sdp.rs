//! Consulta de serviços SDP de um dispositivo remoto (sdpcontrol browse).
//!
//! Formato real da saída (FreeBSD):
//!
//! ```text
//! Record Handle: 00000000
//! Service Class ID List:
//!         Audio Sink (0x110b)
//!         ...
//! Protocol Descriptor List:
//!         L2CAP (0x0100)
//!         ...
//! ```
//!
//! Os registos começam em `Record Handle:` e podem conter UUIDs de 16, 32 ou
//! 128 bits (escritos como cadeia hexadecimal, em vez de apenas `u16`).

use crate::bluetooth::valid_address;
use crate::system;

const SDPCONTROL_PATHS: &[&str] = &["/usr/sbin/sdpcontrol", "/usr/bin/sdpcontrol"];
const UUID_AUDIO_SINK: u32 = 0x110b;
/// Sufixo do UUID base Bluetooth (os 96 bits finais de um UUID de 128 bits).
const BT_BASE_SUFFIX: &str = "-0000-1000-8000-00805f9b34fb";

#[derive(Debug, Clone)]
pub struct SdpService {
    pub name: String,
    pub uuid: String,
    pub classes: Vec<u32>,
    /// Todas as classes de serviço do registo: (nome, UUID).
    pub entries: Vec<(String, String)>,
}

impl SdpService {
    /// Verdadeiro se o serviço for um A2DP Sink (`0x110b` em 16/32 bits, ou o
    /// UUID de 128 bits construído sobre o UUID base Bluetooth).
    pub fn is_audio_sink(&self) -> bool {
        self.classes.contains(&UUID_AUDIO_SINK)
    }
}

pub fn supports_audio_sink(services: &[SdpService]) -> bool {
    services.iter().any(SdpService::is_audio_sink)
}

pub fn describe(services: &[SdpService]) -> String {
    if services.is_empty() {
        return "O dispositivo não anunciou serviços SDP.".to_string();
    }
    let mut text = String::new();
    if supports_audio_sink(services) {
        text.push_str("✔ Suporta saída de som Bluetooth (A2DP Sink).\n\n");
    } else {
        text.push_str("✖ Não foi detetado o serviço A2DP Sink.\n\n");
    }
    // Lista todas as classes de serviço de todos os registos, sem repetições.
    let mut seen: Vec<(String, String)> = Vec::new();
    for service in services {
        for (name, uuid) in &service.entries {
            let key = (name.clone(), uuid.to_ascii_lowercase());
            if seen.contains(&key) {
                continue;
            }
            seen.push(key);
            let shown = if name.is_empty() { "Serviço" } else { name.as_str() };
            text.push_str(&format!("• {} [{}]\n", shown, uuid));
        }
    }
    text
}

fn sdpcontrol_path() -> Result<&'static str, String> {
    SDPCONTROL_PATHS
        .iter()
        .copied()
        .find(|path| std::path::Path::new(path).exists())
        .ok_or_else(|| "sdpcontrol não encontrado (esperado em /usr/sbin).".to_string())
}

/// Extrai a entrada de uma classe de serviço: `(0xHHHH)` (16 bits),
/// `(0xHHHHHHHH)` (32 bits) ou um UUID 128 bits com traços.
/// Devolve o nome, o UUID como cadeia hexadecimal e, quando couber em 32 bits
/// (ou for um UUID derivado da base Bluetooth), o valor numérico correspondente.
fn class_entry(line: &str) -> Option<(String, String, Option<u32>)> {
    let open = line.rfind("(0x")?;
    let name = line[..open].trim().to_string();
    let digits: String = line[open + 6..]
        .chars()
        .take_while(|c| c.is_ascii_hexdigit() || *c == '-')
        .collect();
    if digits.is_empty() {
        return None;
    }
    let uuid = format!("0x{}", digits);
    let lower = digits.to_ascii_lowercase();
    let value = if let Some(head) = lower.strip_suffix(BT_BASE_SUFFIX) {
        u32::from_str_radix(head, 16).ok()
    } else if !lower.contains('-') && lower.len() <= 8 {
        u32::from_str_radix(&lower, 16).ok()
    } else {
        None
    };
    Some((name, uuid, value))
}

pub fn browse_services(address: &str) -> Result<Vec<SdpService>, String> {
    if !valid_address(address) {
        return Err("Endereço Bluetooth inválido.".to_string());
    }
    let program = sdpcontrol_path()?;
    let output = system::run_with_timeout(25, program, &["-a", address, "browse"])?;
    Ok(parse_records(&output))
}

#[derive(Default)]
struct RecordBuilder {
    in_class_list: bool,
    classes: Vec<u32>,
    names: Vec<String>,
    entries: Vec<(String, String)>,
    uuid: Option<String>,
}

impl RecordBuilder {
    fn push(&mut self, line: &str) {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            return;
        }
        let indented = line.starts_with(char::is_whitespace);
        if !indented {
            self.in_class_list = trimmed.starts_with("Service Class ID List");
            return;
        }
        if self.in_class_list {
            if let Some((name, uuid, value)) = class_entry(trimmed) {
                self.entries.push((name.clone(), uuid.clone()));
                self.names.push(name);
                if self.uuid.is_none() {
                    self.uuid = Some(uuid);
                }
                if let Some(v) = value {
                    self.classes.push(v);
                }
            }
        }
    }

    fn finish(self) -> SdpService {
        let name = self
            .names
            .first()
            .filter(|name| !name.is_empty())
            .cloned()
            .unwrap_or_else(|| "Serviço".to_string());
        let uuid = self.uuid.unwrap_or_else(|| {
            self.classes
                .first()
                .map(|value| format!("0x{:04x}", value))
                .unwrap_or_else(|| "-".to_string())
        });
        SdpService {
            name,
            uuid,
            classes: self.classes,
            entries: self.entries,
        }
    }
}

/// Separa a saída em registos SDP a partir de `Record Handle:` (o delimitador
/// correcto do formato) e converte cada registo num `SdpService`.
fn parse_records(output: &str) -> Vec<SdpService> {
    let mut services = Vec::new();
    let mut current: Vec<String> = Vec::new();

    for line in output.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("Record Handle:") {
            if let Some(service) = finish_record(&current) {
                services.push(service);
            }
            current = vec![line.to_string()];
        } else if !current.is_empty() {
            current.push(line.to_string());
        }
    }
    if let Some(service) = finish_record(&current) {
        services.push(service);
    }

    // Fallback: se não houver `Record Handle:` mas houver conteúdo, trata tudo
    // como um único registo.
    if services.is_empty() && !output.trim().is_empty() {
        let all: Vec<String> = output.lines().map(|l| l.to_string()).collect();
        if let Some(service) = finish_record(&all) {
            services.push(service);
        }
    }
    services
}

fn finish_record(lines: &[String]) -> Option<SdpService> {
    if lines.is_empty() {
        return None;
    }
    let mut builder = RecordBuilder::default();
    for line in lines {
        builder.push(line);
    }
    let service = builder.finish();
    // Ignora registos que não tenham classes de serviço.
    if service.classes.is_empty() {
        return None;
    }
    Some(service)
}
