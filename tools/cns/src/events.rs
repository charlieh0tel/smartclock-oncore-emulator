//! The events log: every command that changes the receiver, a line each,
//! with its UTC time.  Positions are never written to it.

use std::fs::OpenOptions;
use std::io::{self, Write};
use std::path::PathBuf;

/// Where events go: appended to a file, or nowhere.
#[derive(Debug)]
pub(crate) struct Events {
    path: Option<PathBuf>,
}

impl Events {
    pub(crate) fn to_file(path: PathBuf) -> Self {
        Self { path: Some(path) }
    }

    pub(crate) fn none() -> Self {
        Self { path: None }
    }

    pub(crate) fn record(&self, line: &str) -> io::Result<()> {
        let Some(path) = &self.path else { return Ok(()) };
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut file = OpenOptions::new().create(true).append(true).open(path)?;
        writeln!(file, "{} {line}", jiff::Timestamp::now().strftime("%Y-%m-%dT%H:%M:%SZ"))
    }
}

#[cfg(test)]
mod tests {
    use super::Events;

    #[test]
    fn appends_timestamped_lines() {
        let dir = std::env::temp_dir().join(format!("cns-events-{}", std::process::id()));
        let path = dir.join("events.log");
        let events = Events::to_file(path.clone());
        events.record("first").expect("writes");
        events.record("second").expect("writes");
        let text = std::fs::read_to_string(&path).expect("reads");
        let lines: Vec<_> = text.lines().collect();
        assert_eq!(lines.len(), 2);
        assert!(lines[0].ends_with("Z first"));
        assert!(lines[1].ends_with("Z second"));
        std::fs::remove_dir_all(dir).expect("cleans up");
    }
}
