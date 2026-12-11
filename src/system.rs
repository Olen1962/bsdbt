//! Execução de comandos do sistema, com ou sem privilégios.
//!
//! O netgraph (hccontrol, ngctl) exige root. A elevação é feita **uma só vez
//! por sessão da aplicação**: na primeira operação privilegiada é lançado um
//! auxiliar (`<elevador> /bin/sh -s`) que fica vivo e recebe os comandos pelo
//! stdin. As operações seguintes reutilizam-no, por isso a senha só é pedida
//! uma vez.
//!
//! A senha nunca é lida nem guardada pela aplicação: quem a recebe é o
//! pkexec/sudo/doas. O que persiste é apenas o auxiliar já autorizado, preso
//! a um pipe privado deste processo. Quando a aplicação termina (botão Sair,
//! fechar a janela, kill, crash...) o pipe fecha, o `sh` lê EOF e termina, e a
//! autorização perde-se; ao reabrir o programa pede-se de novo.
//!
//! As operações compostas usam pequenos scripts `sh` com argumentos
//! posicionais ($1, $2, ...), nunca texto do utilizador interpolado no script
//! (cada argumento é citado com aspas simples antes de ser enviado).
//!
//! Variável de ambiente `BSDBT_ELEVATE`: pkexec (por omissão), doas, sudo ou none.
 
use std::io::{IsTerminal, Read, Write};
use std::os::unix::process::ExitStatusExt;
use std::process::{Child, ChildStdin, Command, ExitStatus, Output, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::Mutex;
use std::thread;
 
pub fn is_root() -> bool {
    unsafe { libc::geteuid() == 0 }
}
 
fn elevation_prefix() -> Result<Vec<String>, String> {
    if is_root() {
        return Ok(Vec::new());
    }
    match std::env::var("BSDBT_ELEVATE").as_deref() {
        Ok("none") => Ok(Vec::new()),
        Ok("doas") => Ok(vec!["doas".to_string(), "-n".to_string()]),
        Ok("sudo") => Ok(vec!["sudo".to_string(), "-n".to_string()]),
        Ok("pkexec") => Ok(vec!["pkexec".to_string()]),
        Ok(other) => Err(format!("Valor inválido em BSDBT_ELEVATE: {}", other)),
        Err(_) => {
            // Auto: preferir sudo se já autorizado, senão doas se funcionar sem senha, senão pkexec
            if Command::new("sudo")
                .args(["-n", "true"])
                .status()
                .map(|s| s.success())
                .unwrap_or(false)
            {
                return Ok(vec!["sudo".to_string(), "-n".to_string()]);
            }
            if Command::new("doas")
                .args(["-n", "true"])
                .status()
                .map(|s| s.success())
                .unwrap_or(false)
            {
                return Ok(vec!["doas".to_string(), "-n".to_string()]);
            }
            Ok(vec!["pkexec".to_string()])
        }
    }
}
 
/// Verdadeiro quando não é preciso elevar (já somos root ou BSDBT_ELEVATE=none).
fn direct_mode() -> bool {
    is_root() || std::env::var("BSDBT_ELEVATE").as_deref() == Ok("none")
}
 
fn has_tty() -> bool {
    std::io::stdin().is_terminal() && std::io::stderr().is_terminal()
}
 
pub fn preauth() {
    if is_root() {
        return;
    }
    match std::env::var("BSDBT_ELEVATE").as_deref() {
        Ok("sudo") => {
            // Pedir a senha no terminal, se existir; em modo puramente GUI
            // isto bloquearia a aplicação sem apresentar qualquer diálogo.
            if has_tty() {
                let _ = Command::new("sudo").arg("-v").status();
            }
        }
        Err(_) => {
            // Auto: aproveitar credenciais sudo já em cache; só pedir senha
            // interativamente quando há um terminal disponível. Sem terminal
            // (lançamento gráfico), a elevação é resolvida mais tarde via
            // pkexec/agente polkit (uma única vez, ao arrancar o auxiliar).
            let sudo_ok = Command::new("sudo")
                .args(["-n", "true"])
                .status()
                .map(|s| s.success())
                .unwrap_or(false);
            if !sudo_ok && has_tty() {
                let _ = Command::new("sudo").arg("-v").status();
            }
        }
        _ => {}
    }
}
 
fn combined_output(output: &Output, elevated: bool) -> String {
    let out = String::from_utf8_lossy(&output.stdout);
    let err = String::from_utf8_lossy(&output.stderr);
    if elevated {
        // Filtrar mensagens comuns/ruidosas do pkexec/polkit
        let filtered: Vec<&str> = err
            .lines()
            .filter(|l| {
                let lower = l.to_ascii_lowercase();
                !(lower.contains("polkit")
                    || lower.contains("request dismissed")
                    || lower.contains("authorization")
                    || lower.contains("dismissed")
                    || lower.contains("error executing command as another user"))
            })
            .collect();
        let err_clean = filtered.join("\n");
        format!("{}\n{}", out, err_clean).trim().to_string()
    } else {
        format!("{}\n{}", out, err).trim().to_string()
    }
}
 
fn finish(output: Output, label: &str, elevated: bool) -> Result<String, String> {
    if output.status.success() {
        return Ok(String::from_utf8_lossy(&output.stdout).into_owned());
    }
    let mut detail = combined_output(&output, elevated);
    if elevated && detail.contains("Authentication is needed to run") {
        detail = "Autenticação necessária para executar um comando do sistema (verifique o adaptador/ação).".to_string();
    }
    if !detail.is_empty() {
        return Err(detail);
    }
    Err(match output.status.code() {
        Some(126) if elevated => "Autorização recusada ou cancelada.".to_string(),
        Some(127) if elevated => "Falha na autenticação (existe um agente polkit em execução?)".to_string(),
        _ => format!("{} falhou: {}", label, output.status),
    })
}
 
// ---------------------------------------------------------------------------
// Auxiliar privilegiado persistente
// ---------------------------------------------------------------------------
 
struct Helper {
    child: Child,
    stdin: Option<ChildStdin>,
    out_rx: Receiver<Vec<u8>>,
    err_rx: Receiver<Vec<u8>>,
    out_buf: Vec<u8>,
    err_buf: Vec<u8>,
}

impl Drop for Helper {
    fn drop(&mut self) {
        // Fecha o stdin do auxiliar para que o `sh` leia EOF e termine.
        // Só então é seguro chamar `child.wait()`, caso contrário o `wait()` pode
        // bloquear se o `sh` estiver parado a escrever no stdout/stderr.
        self.stdin.take();
        let _ = self.child.wait();
        // Esvazia os canais de bomba para que as threads terminem sem bloquear.
        while self.out_rx.try_recv().is_ok() {}
        while self.err_rx.try_recv().is_ok() {}
    }
}
 
enum ExchangeError {
    /// Não foi possível escrever no auxiliar (já morreu).
    Write(String),
    /// O auxiliar fechou os pipes a meio do pedido.
    Closed,
}
 
static HELPER: Mutex<Option<Helper>> = Mutex::new(None);
static COUNTER: AtomicU64 = AtomicU64::new(0);
 
/// Lê continuamente um pipe numa thread e envia os blocos por um canal
/// (assim stdout e stderr nunca bloqueiam um ao outro).
fn pump<R: Read + Send + 'static>(mut reader: R) -> Receiver<Vec<u8>> {
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let mut chunk = [0u8; 4096];
        loop {
            match reader.read(&mut chunk) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    if tx.send(chunk[..n].to_vec()).is_err() {
                        break;
                    }
                }
            }
        }
    });
    rx
}
 
fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}
 
/// Acumula dados até aparecer `needle` seguido do fim de linha. Devolve o que
/// veio antes do marcador e o resto da linha do marcador (código de saída).
fn take_until_marker(
    rx: &Receiver<Vec<u8>>,
    buf: &mut Vec<u8>,
    needle: &[u8],
) -> Option<(Vec<u8>, String)> {
    let mut start = 0;
    loop {
        if let Some(pos) = find_subslice(&buf[start..], needle) {
            let abs_pos = start + pos;
            let after = abs_pos + needle.len();
            if let Some(nl) = buf[after..].iter().position(|&b| b == b'\n') {
                let data = buf[..abs_pos].to_vec();
                let trailer = String::from_utf8_lossy(&buf[after..after + nl])
                    .trim()
                    .to_string();
                buf.drain(..after + nl + 1);
                return Some((data, trailer));
            }
            // A agulha foi encontrada, mas ainda não há nova linha depois:
            // aguarda mais dados. Na próxima iteração retoma a busca em
            // `abs_pos`, sem re-varrer o buffer desde o índice 0.
            start = abs_pos;
        }
        match rx.recv() {
            Ok(chunk) => buf.extend_from_slice(&chunk),
            Err(_) => return None,
        }
    }
}
 
/// Envia um comando ao auxiliar e espera pelo resultado. Cada pedido termina
/// com um marcador único em stdout (com o código de saída) e em stderr.
fn exchange(helper: &mut Helper, command: &str) -> Result<Output, ExchangeError> {
    let token = format!(
        "{}_{}",
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::Relaxed)
    );
    // O stdin do comando é /dev/null para não consumir os pedidos seguintes.
    let request = format!(
        "{command} </dev/null\n\
         bsdbt_rc=$?\n\
         printf '\\n@@BSDBT_END_{token}:%d\\n' \"$bsdbt_rc\"\n\
         printf '\\n@@BSDBT_END_{token}:\\n' >&2\n"
    );
    helper
        .stdin
        .as_mut()
        .unwrap()
        .write_all(request.as_bytes())
        .and_then(|_| helper.stdin.as_mut().unwrap().flush())
        .map_err(|e| ExchangeError::Write(e.to_string()))?;
 
    let needle = format!("\n@@BSDBT_END_{token}:").into_bytes();
    let (stdout, rc) = take_until_marker(&helper.out_rx, &mut helper.out_buf, &needle)
        .ok_or(ExchangeError::Closed)?;
    let (stderr, _) = take_until_marker(&helper.err_rx, &mut helper.err_buf, &needle)
        .ok_or(ExchangeError::Closed)?;
    let code = rc.parse::<i32>().unwrap_or(1);
    Ok(Output {
        status: ExitStatus::from_raw((code & 0xff) << 8),
        stdout,
        stderr,
    })
}
 
/// Lança `<elevador> /bin/sh -s`. É aqui (e só aqui) que o utilizador
/// introduz a senha.
fn start_helper() -> Result<Helper, String> {
    let prefix = elevation_prefix()?;
    let (tool, tool_args) = prefix
        .split_first()
        .ok_or_else(|| "Elevação de privilégios não configurada.".to_string())?;
    let mut child = Command::new(tool)
        .args(tool_args)
        .args(["/bin/sh", "-s"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("Erro ao executar {}: {}", tool, e))?;
    let stdin = child.stdin.take().ok_or("Sem stdin no auxiliar.")?;
    let stdout = child.stdout.take().ok_or("Sem stdout no auxiliar.")?;
    let stderr = child.stderr.take().ok_or("Sem stderr no auxiliar.")?;
    let mut helper = Helper {
        child,
        stdin: Some(stdin),
        out_rx: pump(stdout),
        err_rx: pump(stderr),
        out_buf: Vec::new(),
        err_buf: Vec::new(),
    };
 
    // Handshake: bloqueia até a autenticação terminar (ou ser recusada).
    match exchange(&mut helper, "true") {
        Ok(_) => Ok(helper),
        Err(_) => {
            let status = helper.child.wait().map_err(|e| e.to_string())?;
            let mut stderr_bytes = std::mem::take(&mut helper.err_buf);
            while let Ok(chunk) = helper.err_rx.recv() {
                stderr_bytes.extend_from_slice(&chunk);
            }
            let output = Output {
                status,
                stdout: Vec::new(),
                stderr: stderr_bytes,
            };
            match finish(output, tool, true) {
                Err(message) => {
                    // Dá uma pista concreta quando o sudo/doas não permite lançar
                    // um shell sem password.
                    let who = std::env::var("USER").unwrap_or_else(|_| "utilizador".to_string());
                    let hint = if tool == "sudo" {
                        format!(
                            "Dica: configure o sudoers para permitir o shell sem senha, ex.:\n  {who} ALL=(ALL) NOPASSWD: /bin/sh\nou execute o programa como root."
                        )
                    } else {
                        "Verifique a configuração do seu elevador de privilégios (sudo/doas/pkexec).".to_string()
                    };
                    Err(format!("{message}\n{hint}"))
                }
                Ok(_) => Err("O auxiliar privilegiado terminou inesperadamente.".to_string()),
            }
        }
    }
}
 
/// Executa um comando (já citado para `sh`) no auxiliar, arrancando-o se
/// ainda não existir. Os pedidos são serializados pelo mutex.
fn run_via_helper(command: &str) -> Result<Output, String> {
    let mut guard = HELPER.lock().unwrap_or_else(|e| e.into_inner());
    for attempt in 0..2 {
        if guard.is_none() {
            *guard = Some(start_helper()?);
        }
        let helper = guard.as_mut().expect("auxiliar inicializado");
        match exchange(helper, command) {
            Ok(output) => return Ok(output),
            // O auxiliar morreu entre pedidos (nada foi executado): recomeçar
            // uma vez, o que implica nova autenticação.
            Err(ExchangeError::Write(_)) if attempt == 0 => *guard = None,
            Err(ExchangeError::Write(e)) => {
                *guard = None;
                return Err(format!("Erro ao comunicar com o auxiliar privilegiado: {}", e));
            }
            Err(ExchangeError::Closed) => {
                *guard = None;
                return Err(
                    "O auxiliar privilegiado terminou durante a operação. Tente novamente."
                        .to_string(),
                );
            }
        }
    }
    Err("Não foi possível comunicar com o auxiliar privilegiado.".to_string())
}
 
fn sh_quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', "'\\''"))
}
 
/// Termina o auxiliar privilegiado (fecha o pipe; o `sh` sai ao ler EOF).
/// Chamar à saída da aplicação. Se não for chamado, o sistema fecha o pipe
/// na mesma quando o processo termina.
pub fn shutdown() {
    let mut guard = HELPER.lock().unwrap_or_else(|e| e.into_inner());
    *guard = None;
}
 
/// Executa um programa como root e devolve o stdout.
pub fn run_privileged(program: &str, args: &[&str]) -> Result<String, String> {
    if direct_mode() {
        let output = Command::new(program)
            .args(args)
            .output()
            .map_err(|e| format!("Erro ao executar {}: {}", program, e))?;
        return finish(output, program, false);
    }
    let mut command = sh_quote(program);
    for arg in args {
        command.push(' ');
        command.push_str(&sh_quote(arg));
    }
    let output = run_via_helper(&command)?;
    finish(output, program, true)
}
 
/// Executa um script `sh` como root. Os argumentos chegam como $1, $2, ...
pub fn run_script_privileged(script: &str, args: &[&str]) -> Result<String, String> {
    let mut full: Vec<&str> = vec!["-c", script, "bsdbt"];
    full.extend_from_slice(args);
    run_privileged("/bin/sh", &full)
}
 
/// Executa um programa sem privilégios, com limite de tempo (timeout(1)).
pub fn run_with_timeout(
    seconds: u32,
    program: &str,
    args: &[&str],
) -> Result<String, String> {
    let output = Command::new("/usr/bin/timeout")
        .arg(seconds.to_string())
        .arg(program)
        .args(args)
        .output()
        .map_err(|e| format!("Erro ao executar {}: {}", program, e))?;
    if output.status.code() == Some(124) {
        return Err(format!(
            "{} excedeu o tempo limite de {} s (dispositivo fora de alcance?).",
            program, seconds
        ));
    }
    finish(output, program, false)
}
 