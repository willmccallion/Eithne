//! Changes a machine from the outside, through QEMU's control protocol QMP.

use std::io::{self, Write};
use std::os::unix::net::UnixStream;

use crate::console::Console;
use crate::error::BootError;

/// QEMU accepts no other command before this one.
const FINISH_GREETING: &str = r#"{"execute":"qmp_capabilities"}"#;

const QUERY_DISKS: &str = r#"{"execute":"query-blockstats"}"#;

/// What QEMU puts around a list that it answers with.
const LIST_START: &str = r#"{"return": ["#;
const LIST_END: &str = "]}\n";

/// What QEMU puts around the output of a command.
const OUTPUT_START: &str = r#"{"return": ""#;
const OUTPUT_END: &str = "\"}\n";

#[derive(Debug)]
pub struct Monitor {
    commands: UnixStream,
    replies: Console,
}

impl Monitor {
    pub fn new(stream: UnixStream) -> Result<Self, BootError> {
        let replies = stream.try_clone().map_err(lost_monitor)?;
        let mut monitor = Self {
            commands: stream,
            replies: Console::new(replies),
        };
        monitor.send(FINISH_GREETING)?;
        Ok(monitor)
    }

    /// Runs a command that prints something only if it fails.
    pub fn run(&mut self, command: &str) -> Result<(), BootError> {
        let answer = self.query(command)?;
        if answer.is_empty() {
            return Ok(());
        }
        Err(BootError::Refused {
            command: command.to_owned(),
            answer,
        })
    }

    /// Runs a command and returns what it prints, as in a JSON string.
    pub fn query(&mut self, command: &str) -> Result<String, BootError> {
        self.send(&format!(
            r#"{{"execute":"human-monitor-command","arguments":{{"command-line":"{command}"}}}}"#
        ))?;
        let _events = self.replies.wait_for(OUTPUT_START)?;
        self.replies.wait_for(OUTPUT_END)
    }

    /// Returns the statistics of all disks, as a JSON list without its brackets.
    pub fn disk_statistics(&mut self) -> Result<String, BootError> {
        self.send(QUERY_DISKS)?;
        let _events = self.replies.wait_for(LIST_START)?;
        self.replies.wait_for(LIST_END)
    }

    fn send(&mut self, request: &str) -> Result<(), BootError> {
        writeln!(self.commands, "{request}").map_err(lost_monitor)
    }
}

fn lost_monitor(source: io::Error) -> BootError {
    BootError::host("control QEMU", source)
}
