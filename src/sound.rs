//! Dispositivos de som do sistema (OSS): /dev/sndstat e hw.snd.default_unit.

use std::fs;
use crate::system;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HardwareOutput {
    pub unit: u32,
    pub label: String,
}

#[derive(Clone, Debug, Default)]
pub struct Snapshot {
    pub outputs: Vec<HardwareOutput>,
}

const ACTIVATE_HARDWARE_SCRIPT: &str = r##"
unit="$1"
pids=$(/bin/ps -axo pid=,ppid=,comm=,args= | /usr/bin/awk -v self="$$" -v parent="$PPID" '
    {
        pid = $1 + 0; ppid = $2 + 0; comm = $3;
        sub(/^[[:space:]]*[0-9]+[[:space:]]+[0-9]+[[:space:]]+[^[:space:]]+[[:space:]]*/, "", $0);
        args = $0;
        base = comm;
        sub(/^.*\//, "", base);
        if (pid == self || pid == parent) next;
        if (base ~ /^virtual_oss([0-9]+)?$/ && index(args, "/bluetooth/") > 0) {
            print pid;
        }
    }
')
for p in $pids; do
    /bin/kill -TERM "$p" >/dev/null 2>&1 || true
done
/sbin/sysctl "hw.snd.default_unit=$unit" >/dev/null || exit 1
echo "ok"
"##;

pub fn parse_sndstat(text: &str) -> (Vec<HardwareOutput>, Option<u32>) {
    let mut outputs = Vec::new();
    let mut default_unit = None;
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with("Installed devices from userspace") {
            break;
        }
        let Some(rest) = line.strip_prefix("pcm") else {
            continue;
        };
        let Some((digits, after)) = rest.split_once(':') else {
            continue;
        };
        let Ok(unit) = digits.parse::<u32>() else {
            continue;
        };
        let (Some(open), Some(close)) = (after.find('<'), after.rfind('>')) else {
            continue;
        };
        if close <= open {
            continue;
        }
        let label = after[open + 1..close].trim().to_string();
        let capabilities = &after[close + 1..];
        if !capabilities.contains("play") {
            continue;
        }
        if capabilities.contains("default") {
            default_unit = Some(unit);
        }
        outputs.push(HardwareOutput { unit, label });
    }
    (outputs, default_unit)
}

pub fn snapshot() -> Result<Snapshot, String> {
    let text = fs::read_to_string("/dev/sndstat")
        .map_err(|e| format!("Erro ao ler /dev/sndstat: {}", e))?;
    let (outputs, _default_unit) = parse_sndstat(&text);
    Ok(Snapshot { outputs })
}

pub fn activate_hardware(unit: u32) -> Result<String, String> {
    crate::audio::pulse_detach_bluetooth();
    let unit = unit.to_string();
    system::run_script_privileged(ACTIVATE_HARDWARE_SCRIPT, &[unit.as_str()])
        .map(|output| output.trim().to_string())
}
