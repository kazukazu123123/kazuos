use super::Result;
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
};

// Open the launcher from the taskbar Start button, launch
// Notes from its window, then type. The cursor starts at the
// screen center (640, 400): the Start button center is
// (73, 780), and the first window cascades to (150, 80), so
// its Notes button center is (270, 136). Relative moves are
// split into separate commands of at most 100 each: a PS/2
// packet cannot carry more, and QEMU coalesces the relative
// events of one command into a single overflowing packet.
const COMMANDS: [&str; 27] = [
    r#"{"execute":"qmp_capabilities"}"#,
    r#"{"execute":"input-send-event","arguments":{"events":[{"type":"rel","data":{"axis":"x","value":-100}}]}}"#,
    r#"{"execute":"input-send-event","arguments":{"events":[{"type":"rel","data":{"axis":"x","value":-100}}]}}"#,
    r#"{"execute":"input-send-event","arguments":{"events":[{"type":"rel","data":{"axis":"x","value":-100}}]}}"#,
    r#"{"execute":"input-send-event","arguments":{"events":[{"type":"rel","data":{"axis":"x","value":-100}}]}}"#,
    r#"{"execute":"input-send-event","arguments":{"events":[{"type":"rel","data":{"axis":"x","value":-100}}]}}"#,
    r#"{"execute":"input-send-event","arguments":{"events":[{"type":"rel","data":{"axis":"x","value":-67}}]}}"#,
    r#"{"execute":"input-send-event","arguments":{"events":[{"type":"rel","data":{"axis":"y","value":100}}]}}"#,
    r#"{"execute":"input-send-event","arguments":{"events":[{"type":"rel","data":{"axis":"y","value":100}}]}}"#,
    r#"{"execute":"input-send-event","arguments":{"events":[{"type":"rel","data":{"axis":"y","value":100}}]}}"#,
    r#"{"execute":"input-send-event","arguments":{"events":[{"type":"rel","data":{"axis":"y","value":80}}]}}"#,
    r#"{"execute":"input-send-event","arguments":{"events":[{"type":"btn","data":{"button":"left","down":true}}]}}"#,
    r#"{"execute":"input-send-event","arguments":{"events":[{"type":"btn","data":{"button":"left","down":false}}]}}"#,
    r#"{"execute":"input-send-event","arguments":{"events":[{"type":"rel","data":{"axis":"x","value":100}}]}}"#,
    r#"{"execute":"input-send-event","arguments":{"events":[{"type":"rel","data":{"axis":"x","value":97}}]}}"#,
    r#"{"execute":"input-send-event","arguments":{"events":[{"type":"rel","data":{"axis":"y","value":-100}}]}}"#,
    r#"{"execute":"input-send-event","arguments":{"events":[{"type":"rel","data":{"axis":"y","value":-100}}]}}"#,
    r#"{"execute":"input-send-event","arguments":{"events":[{"type":"rel","data":{"axis":"y","value":-100}}]}}"#,
    r#"{"execute":"input-send-event","arguments":{"events":[{"type":"rel","data":{"axis":"y","value":-100}}]}}"#,
    r#"{"execute":"input-send-event","arguments":{"events":[{"type":"rel","data":{"axis":"y","value":-100}}]}}"#,
    r#"{"execute":"input-send-event","arguments":{"events":[{"type":"rel","data":{"axis":"y","value":-100}}]}}"#,
    r#"{"execute":"input-send-event","arguments":{"events":[{"type":"rel","data":{"axis":"y","value":-44}}]}}"#,
    r#"{"execute":"input-send-event","arguments":{"events":[{"type":"btn","data":{"button":"left","down":true}}]}}"#,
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
        // The launcher and Notes are separate processes now, so
        // each click waits for the previous launch to land in
        // the serial log before the next input goes out.
        let gate = match self.next {
            1 => Some("KAZUOS INPUT READY"),
            13 => Some("launch bin/launcher"),
            24 => Some("launch bin/notes"),
            _ => None,
        };
        if let Some(gate) = gate {
            let data = fs::read(log)?;
            if !String::from_utf8_lossy(&data).contains(gate) {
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
