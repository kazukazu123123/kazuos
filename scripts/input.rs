use super::Result;
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
};

// Open Notes with a real press and release on the centered launcher before typing.
const COMMANDS: [&str; 6] = [
    r#"{"execute":"qmp_capabilities"}"#,
    r#"{"execute":"input-send-event","arguments":{"events":[{"type":"rel","data":{"axis":"x","value":-40}},{"type":"rel","data":{"axis":"y","value":-64}},{"type":"btn","data":{"button":"left","down":true}}]}}"#,
    r#"{"execute":"input-send-event","arguments":{"events":[{"type":"btn","data":{"button":"left","down":false}}]}}"#,
    r#"{"execute":"input-send-event","arguments":{"events":[{"type":"key","data":{"key":{"type":"qcode","data":"a"},"down":true}}]}}"#,
    r#"{"execute":"input-send-event","arguments":{"events":[{"type":"rel","data":{"axis":"x","value":12}},{"type":"rel","data":{"axis":"y","value":-7}},{"type":"btn","data":{"button":"left","down":true}}]}}"#,
    r#"{"execute":"input-send-event","arguments":{"events":[{"type":"key","data":{"key":{"type":"qcode","data":"a"},"down":false}},{"type":"btn","data":{"button":"left","down":false}}]}}"#,
];

pub struct Injection {
    next: usize,
    path: PathBuf,
}
impl Injection {
    pub fn attach(cmd: &mut Command, dir: &Path) -> Result<Self> {
        let path = dir.join("qmp.log");
        cmd.args(["-qmp", "stdio"])
            .stdin(Stdio::piped())
            .stdout(fs::File::create_new(&path)?);
        Ok(Self { next: 0, path })
    }
    // The main VM deadline bounds every step, including the QMP handshake.
    pub fn step(&mut self, child: &mut Child, log: &Path) -> Result<()> {
        if self.next == COMMANDS.len() {
            return Ok(());
        }
        let replies = fs::read_to_string(&self.path)?;
        if replies.contains("\"error\"") {
            return Err(format!("QMP input rejected; inspect {}", self.path.display()).into());
        }
        if !replies.contains("\"QMP\"") || replies.matches("\"return\"").count() < self.next {
            return Ok(());
        }
        if self.next == 1 {
            let data = fs::read(log)?;
            if !String::from_utf8_lossy(&data)
                .lines()
                .any(|s| s.trim() == "KAZUOS INPUT READY")
            {
                return Ok(());
            }
        }
        let command = format!("{}\n", COMMANDS[self.next]);
        child
            .stdin
            .as_mut()
            .ok_or("missing QMP pipe")?
            .write_all(command.as_bytes())?;
        self.next += 1;
        Ok(())
    }
}
