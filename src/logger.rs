use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};

use anyhow::{Context, Result};

use crate::config::data_dir;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LogLevel {
    Info,
    Step,
    Success,
    Warning,
    Error,
}

impl LogLevel {
    pub fn label(self) -> &'static str {
        match self {
            Self::Info => "INFO",
            Self::Step => "STEP",
            Self::Success => "SUCCESS",
            Self::Warning => "WARNING",
            Self::Error => "ERROR",
        }
    }
}

#[derive(Clone, Debug)]
pub struct LogEvent {
    pub level: LogLevel,
    pub timestamp: String,
    pub message: String,
}

#[derive(Clone)]
pub struct Logger {
    file: Arc<Mutex<File>>,
    ui: Option<Sender<LogEvent>>,
    pub path: PathBuf,
}

impl Logger {
    pub fn new(ui: Option<Sender<LogEvent>>) -> Result<Self> {
        let logs = data_dir().join("logs");
        fs::create_dir_all(&logs)?;
        let path = logs.join(format!(
            "onderhoud_{}.log",
            chrono::Local::now().format("%Y%m%d_%H%M%S")
        ));
        let file = OpenOptions::new().create(true).append(true).open(&path)?;
        Ok(Self {
            file: Arc::new(Mutex::new(file)),
            ui,
            path,
        })
    }

    pub fn log(&self, message: impl Into<String>, level: LogLevel) {
        let message = message.into().trim_end().to_owned();
        if message.is_empty() {
            return;
        }
        let event = LogEvent {
            level,
            timestamp: chrono::Local::now().format("%H:%M:%S").to_string(),
            message,
        };
        if let Ok(mut file) = self.file.lock() {
            let _ = writeln!(
                file,
                "{} [{}] [{}] {}",
                chrono::Local::now().format("%Y-%m-%d %H:%M:%S"),
                level.label(),
                level.label(),
                event.message
            );
            let _ = file.flush();
        }
        if let Some(tx) = &self.ui {
            let _ = tx.send(event);
        }
    }

    pub fn export(&self, destination: &PathBuf) -> Result<()> {
        if let Ok(mut file) = self.file.lock() {
            file.flush()?;
        }
        fs::copy(&self.path, destination)
            .with_context(|| format!("log exporteren naar {} is mislukt", destination.display()))?;
        Ok(())
    }
}
