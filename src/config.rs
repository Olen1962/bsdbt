//! Configuração da aplicação em ~/.config/bsdbt/config (texto simples chave=valor).
//!
//! output          = hw:<unidade>  ou  bt:<mac em minúsculas>
//! bluetooth_name  = nome do dispositivo Bluetooth (para o religar)
//! pin             = PIN de emparelhamento (1 a 16 dígitos)
//! language        = código de idioma
//! auto_apply      = true | false  (restaurar a saída ao iniciar)

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;

/// Dispositivo emparelhado através desta aplicação (guardado como `paired=<mac>|<nome>`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PairedDevice {
    pub name: String,
    pub address: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Config {
    pub paired: Vec<PairedDevice>,
    pub output: Option<String>,
    pub bluetooth_name: Option<String>,
    pub pin: Option<String>,
    pub auto_apply: bool,
    pub language: Option<String>,
}

impl Config {
    pub fn parse(text: &str) -> Self {
        let mut config = Config::default();
        for line in text.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            let value = value.trim();
            match key.trim() {
                "output" if !value.is_empty() => config.output = Some(value.to_string()),
                "bluetooth_name" if !value.is_empty() => config.bluetooth_name = Some(value.to_string()),
                "pin" if !value.is_empty() => config.pin = Some(value.to_string()),
                "paired" => {
                    if let Some((address, name)) = value.split_once('|') {
                        if crate::bluetooth::valid_address(address.trim()) {
                            config.add_paired(name.trim(), address.trim());
                        }
                    }
                }
                "auto_apply" => config.auto_apply = value == "true" || value == "1",
                "language" if !value.is_empty() => {
                    config.language = Some(value.to_string());
                }
                _ => {}
            }
        }
        config
    }

    /// Regista (ou atualiza o nome de) um dispositivo emparelhado.
    pub fn add_paired(&mut self, name: &str, address: &str) {
        let address = address.to_ascii_lowercase();
        let name = name.replace(['\n', '|'], " ");
        match self.paired.iter_mut().find(|p| p.address == address) {
            Some(existing) => existing.name = name,
            None => self.paired.push(PairedDevice { name, address }),
        }
    }

    /// Esquece um dispositivo emparelhado (e a saída guardada, se era ele).
    pub fn remove_paired(&mut self, address: &str) {
        let address = address.to_ascii_lowercase();
        self.paired.retain(|p| p.address != address);
        if self.output.as_deref() == Some(format!("bt:{address}").as_str()) {
            self.output = None;
            self.bluetooth_name = None;
        }
    }

    /// Configurações antigas só tinham `output=bt:<mac>` e `bluetooth_name`:
    /// converte-as numa entrada de emparelhado.
    fn migrate(&mut self) {
        let legacy = match (&self.output, &self.bluetooth_name) {
            (Some(output), Some(name)) => output
                .strip_prefix("bt:")
                .filter(|address| crate::bluetooth::valid_address(address))
                .map(|address| (name.clone(), address.to_string())),
            _ => None,
        };
        if let Some((name, address)) = legacy {
            self.add_paired(&name, &address);
        }
    }

    pub fn serialize(&self) -> String {
        let mut text = String::new();
        for device in &self.paired {
            text.push_str(&format!("paired={}|{}\n", device.address, device.name));
        }
        if let Some(output) = &self.output {
            text.push_str(&format!("output={}\n", output.replace('\n', " ")));
        }
        if let Some(name) = &self.bluetooth_name {
            text.push_str(&format!("bluetooth_name={}\n", name.replace('\n', " ")));
        }
        if let Some(pin) = &self.pin {
            text.push_str(&format!("pin={}\n", pin.replace('\n', " ")));
        }
        if let Some(language) = &self.language {
            text.push_str(&format!("language={}\n", language.replace('\n', " ")));
        }
        text.push_str(&format!("auto_apply={}\n", self.auto_apply));
        text
    }
}

fn config_path() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))?;
    Some(base.join("bsdbt").join("config"))
}

pub fn load() -> Config {
    config_path()
        .and_then(|path| fs::read_to_string(path).ok())
        .map(|text| {
            let mut config = Config::parse(&text);
            config.migrate();
            config
        })
        .unwrap_or_default()
}

pub fn save(config: &Config) -> Result<(), String> {
    let path = config_path()
        .ok_or_else(|| "Não foi possível determinar a pasta de configuração.".to_string())?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("Erro ao criar {}: {}", parent.display(), e))?;
    }
    fs::write(&path, config.serialize())
        .map_err(|e| format!("Erro ao gravar {}: {}", path.display(), e))?;
    // O ficheiro contém o PIN: só o utilizador o deve poder ler.
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600))
        .map_err(|e| format!("Erro ao ajustar permissões de {}: {}", path.display(), e))
}