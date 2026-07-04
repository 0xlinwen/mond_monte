use crate::apply::apply_envelope;
use crate::config::ViewerConfig;
use crate::parser::parse_market_data_envelope;
use crate::state::SharedState;
use algo_mm_core::InstrumentId;
use algo_mm_engine::MarketDataEngine;
use algo_mm_valuation::{SignalRegistry, ValuationRuntime};
use anyhow::{Context, Result, bail};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::thread;
use std::time::Duration;

pub(crate) fn nats_worker(config: ViewerConfig, shared: SharedState) {
    let registry = SignalRegistry::with_builtins();
    let valuation =
        ValuationRuntime::from_configs(&[], &registry).expect("empty valuation runtime must build");
    let mut engine = MarketDataEngine::new(valuation, Vec::<InstrumentId>::new());

    loop {
        shared.set_connection(
            "connecting",
            format!("connecting to NATS at {}", config.nats_label),
        );
        match run_nats_once(&config, &shared, &mut engine) {
            Ok(()) => {
                shared.set_connection("disconnected", "NATS connection closed");
            }
            Err(error) => {
                eprintln!("market data viewer NATS loop failed: {error:#}");
                shared.set_connection("disconnected", format!("{error:#}"));
            }
        }
        thread::sleep(Duration::from_secs(2));
    }
}

fn run_nats_once(
    config: &ViewerConfig,
    shared: &SharedState,
    engine: &mut MarketDataEngine,
) -> Result<()> {
    let mut client = NatsClient::connect(&config.nats_addr, &config.subjects)?;
    shared.set_connection(
        "connected",
        format!("subscribed to {}", config.subjects.join(", ")),
    );

    loop {
        let message = client.next_message()?;
        match parse_market_data_envelope(&message.payload) {
            Ok(Some(envelope)) => {
                if let Some(applied) = apply_envelope(envelope, engine, config.book_depth)? {
                    shared.apply_books(applied);
                }
            }
            Ok(None) => {}
            Err(error) => {
                eprintln!(
                    "failed to parse market data envelope on {}: {error:#}",
                    message.subject
                );
                shared.set_connection("connected", format!("bad envelope: {error:#}"));
            }
        }
    }
}

struct NatsClient {
    reader: BufReader<TcpStream>,
    writer: TcpStream,
}

impl NatsClient {
    fn connect(addr: &str, subjects: &[String]) -> Result<Self> {
        let stream =
            TcpStream::connect(addr).with_context(|| format!("failed to connect {addr}"))?;
        stream
            .set_nodelay(true)
            .context("failed to set TCP_NODELAY")?;
        let writer = stream
            .try_clone()
            .context("failed to clone NATS TCP stream")?;
        let mut client = Self {
            reader: BufReader::new(stream),
            writer,
        };
        client.read_info_line()?;
        client.write_line(
            r#"CONNECT {"verbose":false,"pedantic":false,"name":"algo-mm-market-data-viewer"}"#,
        )?;
        for (index, subject) in subjects.iter().enumerate() {
            client.write_line(&format!("SUB {subject} {}", index + 1))?;
        }
        client.write_line("PING")?;
        client.flush()?;
        Ok(client)
    }

    fn read_info_line(&mut self) -> Result<()> {
        let mut line = String::new();
        self.reader
            .read_line(&mut line)
            .context("failed to read NATS INFO line")?;
        if !line.starts_with("INFO ") {
            bail!("expected NATS INFO line, received {}", line.trim_end());
        }
        Ok(())
    }

    fn write_line(&mut self, line: &str) -> Result<()> {
        self.writer
            .write_all(line.as_bytes())
            .context("failed to write NATS command")?;
        self.writer
            .write_all(b"\r\n")
            .context("failed to write NATS command terminator")?;
        Ok(())
    }

    fn flush(&mut self) -> Result<()> {
        self.writer.flush().context("failed to flush NATS client")
    }

    fn next_message(&mut self) -> Result<NatsMessage> {
        loop {
            let mut line = String::new();
            let bytes = self
                .reader
                .read_line(&mut line)
                .context("failed to read NATS protocol line")?;
            if bytes == 0 {
                bail!("NATS connection closed");
            }
            let line = line.trim_end_matches(['\r', '\n']);
            if line == "PING" {
                self.write_line("PONG")?;
                self.flush()?;
                continue;
            }
            if line == "PONG" || line == "+OK" || line.starts_with("INFO ") {
                continue;
            }
            if let Some(message) = self.read_message(line)? {
                return Ok(message);
            }
            if line.starts_with("-ERR") {
                bail!("NATS server error: {line}");
            }
        }
    }

    fn read_message(&mut self, line: &str) -> Result<Option<NatsMessage>> {
        let parts = line.split_whitespace().collect::<Vec<_>>();
        if parts.first().copied() != Some("MSG") {
            return Ok(None);
        }
        if parts.len() != 4 && parts.len() != 5 {
            bail!("invalid NATS MSG line: {line}");
        }
        let subject = parts[1].to_owned();
        let size_index = parts.len() - 1;
        let size = parts[size_index]
            .parse::<usize>()
            .with_context(|| format!("invalid NATS message size in {line}"))?;
        let mut payload = vec![0_u8; size];
        self.reader
            .read_exact(&mut payload)
            .context("failed to read NATS payload")?;
        let mut terminator = [0_u8; 2];
        self.reader
            .read_exact(&mut terminator)
            .context("failed to read NATS payload terminator")?;
        if terminator != *b"\r\n" {
            bail!("invalid NATS payload terminator");
        }
        Ok(Some(NatsMessage { subject, payload }))
    }
}

struct NatsMessage {
    subject: String,
    payload: Vec<u8>,
}
