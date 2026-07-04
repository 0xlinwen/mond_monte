mod lookaheads;
mod samplers;

use algo_mm_config::DataCaptureConfig;
use algo_mm_core::{BookEvent, BookLevel, InstrumentId, Side, SignalId, Timestamp};
use algo_mm_engine::{
    ClockTick, EventLoopClockConfig, EventLoopHandler, MarketDataEngine, MarketDataEngineCycle,
    MarketDataPacket, MarketDataUpdate, SourceExchange, VenueEventLoop,
};
use algo_mm_market_data::replay::{HistoricalMarketDataReader, HistoricalReplayRun};
#[cfg(feature = "profiling")]
use algo_mm_valuation::TimedCounter;
use algo_mm_valuation::{SignalNotification, SignalRegistry, SignalSnapshot, SignalValue};
use anyhow::{Context, Result, anyhow, bail};
use chrono::{DateTime, SecondsFormat, Utc};
use lookaheads::{LookaheadInstance, LookaheadKind, LookaheadNode};
use samplers::SamplerNode;
use serde::Serialize;
use serde_json::{Value as JsonValue, json};
#[cfg(feature = "profiling")]
use std::fmt::Write as _;
#[cfg(feature = "profiling")]
use std::time::{Duration, Instant};
use std::{
    collections::{BTreeMap, BTreeSet},
    env, fs,
    io::{self, Read},
    path::{Component, Path, PathBuf},
};

const DEFAULT_INIT_LOOKBACK_NS: Timestamp = 10 * 1_000_000_000;

const SIGNAL_CAPTURE_ROOT_ENV: &str = "SIGNAL_CAPTURE_ROOT";

fn main() -> Result<()> {
    dotenvy::dotenv().ok();

    let args = Args::parse(env::args().skip(1))?;
    let spec_json = args.read_spec()?;
    let config = DataCaptureConfig::from_json(&spec_json)?;
    let output_path = resolve_output_path(args.output_path, &config)?;

    let output = if args.trace_json {
        let mut run = HistoricalSignalTraceRun::new(
            config,
            args.market_data_root,
            args.market_data_config,
            args.viewer_instruments,
        )?;
        run.run_json(args.book_depth)?
    } else {
        let mut run =
            HistoricalSignalDumpRun::new(config, args.market_data_root, args.market_data_config)?;
        let csv = run.run_csv()?;
        #[cfg(feature = "profiling")]
        if let Some(summary) = run.profiling_summary() {
            eprintln!("{summary}");
        }
        csv
    };
    create_output_parent(&output_path)?;
    fs::write(&output_path, output)
        .with_context(|| format!("failed to write {}", output_path.display()))?;
    Ok(())
}

fn resolve_output_path(
    cli_output_path: Option<PathBuf>,
    config: &DataCaptureConfig,
) -> Result<PathBuf> {
    if let Some(output_path) = cli_output_path {
        return Ok(output_path);
    }
    if let Some(output_path) = &config.output_path {
        return Ok(PathBuf::from(output_path));
    }

    let name = config.name.as_deref().context(
        "output_path is required in the spec or as --output-path unless name is provided",
    )?;
    capture_output_path(name)
}

fn capture_output_path(name: &str) -> Result<PathBuf> {
    validate_capture_name(name)?;
    let capture_root = env::var_os(SIGNAL_CAPTURE_ROOT_ENV).with_context(|| {
        format!("{SIGNAL_CAPTURE_ROOT_ENV} is required when name is provided without output_path")
    })?;
    Ok(PathBuf::from(capture_root).join(name).join("capture.csv"))
}

fn validate_capture_name(name: &str) -> Result<()> {
    if name.is_empty() || name.contains('/') || name.contains('\\') {
        bail!("name must be a single directory name");
    }

    let mut components = Path::new(name).components();
    match (components.next(), components.next()) {
        (Some(Component::Normal(_)), None) => Ok(()),
        _ => bail!("name must be a single directory name"),
    }
}

fn create_output_parent(output_path: &Path) -> Result<()> {
    if let Some(parent) = output_path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)
                .with_context(|| format!("failed to create {}", parent.display()))?;
        }
    }
    Ok(())
}

#[derive(Default)]
struct Args {
    spec_path: Option<PathBuf>,
    output_path: Option<PathBuf>,
    market_data_root: Option<PathBuf>,
    market_data_config: Option<PathBuf>,
    trace_json: bool,
    viewer_instruments: Vec<InstrumentId>,
    book_depth: usize,
}

impl Args {
    fn parse<I>(mut args: I) -> Result<Self>
    where
        I: Iterator<Item = String>,
    {
        let mut parsed = Self::default();

        while let Some(arg) = args.next() {
            match arg.as_str() {
                "--spec" => {
                    parsed.spec_path = Some(PathBuf::from(required_arg(&mut args, "--spec")?))
                }
                "--output-path" => {
                    parsed.output_path =
                        Some(PathBuf::from(required_arg(&mut args, "--output-path")?))
                }
                "--market-data-root" => {
                    parsed.market_data_root = Some(PathBuf::from(required_arg(
                        &mut args,
                        "--market-data-root",
                    )?))
                }
                "--market-data-config" => {
                    parsed.market_data_config = Some(PathBuf::from(required_arg(
                        &mut args,
                        "--market-data-config",
                    )?))
                }
                "--trace-json" => parsed.trace_json = true,
                "--viewer-instrument" => {
                    parsed
                        .viewer_instruments
                        .push(InstrumentId::from(required_arg(
                            &mut args,
                            "--viewer-instrument",
                        )?))
                }
                "--book-depth" => {
                    let value = required_arg(&mut args, "--book-depth")?;
                    parsed.book_depth = value
                        .parse::<usize>()
                        .with_context(|| format!("invalid --book-depth {value}"))?;
                    if parsed.book_depth == 0 {
                        bail!("--book-depth must be positive");
                    }
                }
                "--help" | "-h" => {
                    print_usage();
                    std::process::exit(0);
                }
                other => bail!("unknown argument {other}"),
            }
        }

        if parsed.book_depth == 0 {
            parsed.book_depth = 10;
        }
        Ok(parsed)
    }

    fn read_spec(&self) -> Result<String> {
        if let Some(path) = &self.spec_path {
            return fs::read_to_string(path)
                .with_context(|| format!("failed to read spec {}", path.display()));
        }

        let mut input = String::new();
        io::stdin()
            .read_to_string(&mut input)
            .context("failed to read spec from stdin")?;
        Ok(input)
    }
}

fn required_arg<I>(args: &mut I, flag: &str) -> Result<String>
where
    I: Iterator<Item = String>,
{
    args.next()
        .ok_or_else(|| anyhow!("{flag} requires a value"))
}

fn print_usage() {
    eprintln!(
        "usage: signal_dump [--spec <PATH>] [--output-path <PATH>] [--market-data-root <PATH>] [--market-data-config <PATH>] [--trace-json [--viewer-instrument <INSTRUMENT>]... [--book-depth <N>]]"
    );
}

struct HistoricalSignalDumpRun {
    replay: HistoricalReplayRun,
    event_loop: VenueEventLoop,
    market_data: MarketDataEngine,
    data_capture: DataCaptureProcess,
}

#[cfg(feature = "profiling")]
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct SignalDumpProfile {
    enabled: bool,
    replay_load_total: TimedCounter,
    packet_apply: TimedCounter,
    market_data_update: TimedCounter,
    capture_update: TimedCounter,
    before_end_packet: TimedCounter,
    capture_before_end_packet: TimedCounter,
    end_of_packet: TimedCounter,
    after_packet: TimedCounter,
    capture_after_packet: TimedCounter,
    clock_samples: TimedCounter,
    time_lookaheads: TimedCounter,
    event_clock_lookaheads: TimedCounter,
    signal_lookaheads: TimedCounter,
    sampler_cycle: TimedCounter,
    sampler_end_of_packet: TimedCounter,
    append_rows: TimedCounter,
    row_signal_snapshots: TimedCounter,
    lookahead_instantiate: TimedCounter,
    csv_total: TimedCounter,
    csv_rows: TimedCounter,
    packets_loaded: u64,
    updates_loaded: u64,
    cycles_seen: u64,
    rows_emitted: u64,
    lookahead_instances_created: u64,
}

#[cfg(feature = "profiling")]
impl SignalDumpProfile {
    fn enabled(&self) -> bool {
        self.enabled
    }

    fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
    }

    fn summary(&self) -> String {
        let mut output = String::new();
        writeln!(&mut output, "signal_dump:").expect("write to string");
        writeln!(&mut output, "  packets_loaded: {}", self.packets_loaded)
            .expect("write to string");
        writeln!(&mut output, "  updates_loaded: {}", self.updates_loaded)
            .expect("write to string");
        writeln!(&mut output, "  cycles_seen: {}", self.cycles_seen).expect("write to string");
        writeln!(&mut output, "  rows_emitted: {}", self.rows_emitted).expect("write to string");
        writeln!(
            &mut output,
            "  lookahead_instances_created: {}",
            self.lookahead_instances_created
        )
        .expect("write to string");
        write_profile_counter_line(&mut output, "replay_load_total", &self.replay_load_total);
        write_profile_counter_line(&mut output, "packet_apply", &self.packet_apply);
        write_profile_counter_line(&mut output, "market_data_update", &self.market_data_update);
        write_profile_counter_line(&mut output, "capture_update", &self.capture_update);
        write_profile_counter_line(&mut output, "before_end_packet", &self.before_end_packet);
        write_profile_counter_line(
            &mut output,
            "capture_before_end_packet",
            &self.capture_before_end_packet,
        );
        write_profile_counter_line(&mut output, "end_of_packet", &self.end_of_packet);
        write_profile_counter_line(&mut output, "after_packet", &self.after_packet);
        write_profile_counter_line(
            &mut output,
            "capture_after_packet",
            &self.capture_after_packet,
        );
        write_profile_counter_line(&mut output, "clock_samples", &self.clock_samples);
        write_profile_counter_line(&mut output, "time_lookaheads", &self.time_lookaheads);
        write_profile_counter_line(
            &mut output,
            "event_clock_lookaheads",
            &self.event_clock_lookaheads,
        );
        write_profile_counter_line(&mut output, "signal_lookaheads", &self.signal_lookaheads);
        write_profile_counter_line(&mut output, "sampler_cycle", &self.sampler_cycle);
        write_profile_counter_line(
            &mut output,
            "sampler_end_of_packet",
            &self.sampler_end_of_packet,
        );
        write_profile_counter_line(&mut output, "append_rows", &self.append_rows);
        write_profile_counter_line(
            &mut output,
            "row_signal_snapshots",
            &self.row_signal_snapshots,
        );
        write_profile_counter_line(
            &mut output,
            "lookahead_instantiate",
            &self.lookahead_instantiate,
        );
        write_profile_counter_line(&mut output, "csv_total", &self.csv_total);
        write_profile_counter_line(&mut output, "csv_rows", &self.csv_rows);
        output
    }
}

impl HistoricalSignalDumpRun {
    fn new(
        config: DataCaptureConfig,
        market_data_root: Option<PathBuf>,
        market_data_config: Option<PathBuf>,
    ) -> Result<Self> {
        let output_format = config.output_format.as_deref().unwrap_or("csv");
        if output_format != "csv" {
            bail!("SignalDump currently supports csv output, got {output_format}");
        }

        let start_ns = required_timestamp_ns(config.start_ts.as_ref(), "start_ts")?;
        let end_ns = required_timestamp_ns(config.end_ts.as_ref(), "end_ts")?;
        let init_ns = init_ns_from_config(&config, start_ns)?;
        if init_ns > start_ns {
            bail!("init_ts must be <= start_ts");
        }
        if start_ns >= end_ns {
            bail!("start_ts must be < end_ts");
        }

        let registry = SignalRegistry::with_builtins();
        let instruments = feed_instruments_from_config(&config)?;
        #[cfg(feature = "profiling")]
        let profiling_enabled = profiling_enabled_from_env();
        let market_data =
            MarketDataEngine::from_signal_configs(&config.signals, instruments.clone(), &registry)?;
        #[cfg(feature = "profiling")]
        let market_data = {
            let mut market_data = market_data;
            market_data.set_profiling_enabled(profiling_enabled);
            market_data
        };
        let data_capture = DataCaptureProcess::new(&config, start_ns, end_ns)?;
        let clock_config = capture_event_loop_clock_config(&config, start_ns)?;
        #[cfg(feature = "profiling")]
        let data_capture = {
            let mut data_capture = data_capture;
            data_capture.set_profiling_enabled(profiling_enabled);
            data_capture
        };
        let replay = HistoricalReplayRun::new(
            HistoricalMarketDataReader::new(market_data_root, market_data_config)?,
            instruments,
            init_ns,
            end_ns,
        )?;
        #[cfg(feature = "profiling")]
        let replay = {
            let mut replay = replay;
            replay.set_profiling_enabled(profiling_enabled);
            replay
        };
        let event_loop = VenueEventLoop::new(init_ns, end_ns, clock_config)?;

        Ok(Self {
            replay,
            event_loop,
            market_data,
            data_capture,
        })
    }

    fn run_csv(&mut self) -> Result<String> {
        #[cfg(feature = "profiling")]
        let replay_start = self.data_capture.profile.enabled().then(Instant::now);
        let packets = self.replay.load_packets()?;
        #[cfg(feature = "profiling")]
        {
            if let Some(replay_start) = replay_start {
                self.data_capture
                    .profile
                    .replay_load_total
                    .record(replay_start.elapsed());
            }
            self.data_capture.profile.packets_loaded = packets.len() as u64;
            self.data_capture.profile.updates_loaded =
                packets.iter().map(|packet| packet.len() as u64).sum();
        }
        {
            let mut handler = SignalDumpCsvHandler {
                market_data: &mut self.market_data,
                data_capture: &mut self.data_capture,
            };
            self.event_loop.run_replay(packets, &mut handler)?;
        }
        self.data_capture
            .fulfill_remaining_time_lookaheads(&self.market_data);

        #[cfg(feature = "profiling")]
        {
            Ok(self.data_capture.to_csv_profiled())
        }
        #[cfg(not(feature = "profiling"))]
        {
            Ok(self.data_capture.to_csv())
        }
    }

    #[cfg(feature = "profiling")]
    fn profiling_summary(&self) -> Option<String> {
        if !self.market_data.profiling_enabled() {
            return None;
        }
        let mut summary = self.data_capture.profile.summary();
        summary.push_str(&self.replay.profiling_summary());
        summary.push_str(&self.market_data.profiling_summary());
        Some(summary)
    }
}

struct SignalDumpCsvHandler<'a> {
    market_data: &'a mut MarketDataEngine,
    data_capture: &'a mut DataCaptureProcess,
}

impl EventLoopHandler for SignalDumpCsvHandler<'_> {
    type Error = anyhow::Error;

    fn on_clock_tick(&mut self, tick: ClockTick) -> Result<()> {
        self.data_capture.on_clock_tick(tick, self.market_data);
        Ok(())
    }

    fn on_market_data_packet(&mut self, packet: MarketDataPacket) -> Result<()> {
        let packet_timestamp = packet.timestamp();
        self.data_capture
            .fulfill_time_lookaheads_before(packet_timestamp, self.market_data);
        apply_packet_to_capture(packet, self.market_data, self.data_capture);
        finish_packet_capture(packet_timestamp, self.market_data, self.data_capture);
        Ok(())
    }
}

fn capture_event_loop_clock_config(
    config: &DataCaptureConfig,
    start_ns: Timestamp,
) -> Result<EventLoopClockConfig> {
    let mut clock_config = EventLoopClockConfig::from_signal_configs(&config.signals)?;
    for (sampler_index, sampler_config) in config.samplers.iter().enumerate() {
        let sampler = SamplerNode::from_config(sampler_config)?;
        if let Some(interval_ns) = sampler.clock_interval_ns() {
            clock_config =
                clock_config.with_timer_clock(sampler_index, interval_ns, Some(start_ns))?;
        }
    }
    Ok(clock_config)
}

struct HistoricalSignalTraceRun {
    replay: HistoricalReplayRun,
    event_loop: VenueEventLoop,
    market_data: MarketDataEngine,
    start_ns: Timestamp,
    end_ns: Timestamp,
    viewer_instruments: Vec<InstrumentId>,
    signal_ids: Vec<SignalId>,
    signal_labels: BTreeMap<SignalId, String>,
}

#[derive(Serialize)]
struct SignalTraceOutput {
    schema_version: u8,
    viewer_instrument: String,
    viewer_instruments: Vec<String>,
    start_ns: Timestamp,
    end_ns: Timestamp,
    start: String,
    end: String,
    book_depth: usize,
    signals: Vec<TraceSignal>,
    frames: Vec<TraceFrame>,
}

#[derive(Serialize)]
struct TraceSignal {
    id: String,
    label: String,
}

#[derive(Serialize)]
struct TraceFrame {
    index: usize,
    kind: &'static str,
    packet_index: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    packet_update_index: Option<usize>,
    packet_update_count: usize,
    timestamp_ns: Timestamp,
    timestamp: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    update: Option<TraceUpdate>,
    book: TraceBook,
    books: Vec<TraceBook>,
    signals: BTreeMap<String, TraceSignalSnapshot>,
    notifications: Vec<TraceNotification>,
}

#[derive(Serialize)]
struct TraceUpdate {
    update_type: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    instrument: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    source_event_type: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    packet_exchanges: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    packet_instruments: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    side: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    price: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    qty_before: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    qty_after: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    level: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    order_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    order_qty_after: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    trade_side: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    trade_price: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    trade_quantity: Option<f64>,
}

#[derive(Clone, Serialize)]
struct TraceBook {
    instrument: String,
    bids: Vec<TraceBookLevel>,
    asks: Vec<TraceBookLevel>,
    #[serde(skip_serializing_if = "Option::is_none")]
    best_bid: Option<TraceBookLevel>,
    #[serde(skip_serializing_if = "Option::is_none")]
    best_ask: Option<TraceBookLevel>,
}

#[derive(Clone, Serialize)]
struct TraceBookLevel {
    price: f64,
    quantity: f64,
}

#[derive(Serialize)]
struct TraceSignalSnapshot {
    is_valid: bool,
    formatted: String,
    value: JsonValue,
}

#[derive(Serialize)]
struct TraceNotification {
    id: String,
    value_dirty: bool,
    validity_changed: bool,
}

impl HistoricalSignalTraceRun {
    fn new(
        config: DataCaptureConfig,
        market_data_root: Option<PathBuf>,
        market_data_config: Option<PathBuf>,
        viewer_instruments: Vec<InstrumentId>,
    ) -> Result<Self> {
        let start_ns = required_timestamp_ns(config.start_ts.as_ref(), "start_ts")?;
        let end_ns = required_timestamp_ns(config.end_ts.as_ref(), "end_ts")?;
        let init_ns = init_ns_from_config(&config, start_ns)?;
        if init_ns > start_ns {
            bail!("init_ts must be <= start_ts");
        }
        if start_ns >= end_ns {
            bail!("start_ts must be < end_ts");
        }

        let registry = SignalRegistry::with_builtins();
        let mut instruments = feed_instruments_from_config(&config)?;
        let viewer_instruments = if viewer_instruments.is_empty() {
            instruments.iter().cloned().collect::<Vec<_>>()
        } else {
            viewer_instruments
        };
        if viewer_instruments.is_empty() {
            bail!("--viewer-instrument is required when the spec has no feeds");
        }
        for instrument in &viewer_instruments {
            instruments.insert(instrument.clone());
        }
        let signal_labels = signal_labels_from_config(&config);
        let signal_ids = config.capture_signals.clone();
        let event_loop = VenueEventLoop::new(
            init_ns,
            end_ns,
            EventLoopClockConfig::from_signal_configs(&config.signals)?,
        )?;
        let market_data =
            MarketDataEngine::from_signal_configs(&config.signals, instruments.clone(), &registry)?;
        let replay = HistoricalReplayRun::new(
            HistoricalMarketDataReader::new(market_data_root, market_data_config)?,
            instruments,
            init_ns,
            end_ns,
        )?;

        Ok(Self {
            replay,
            event_loop,
            market_data,
            start_ns,
            end_ns,
            viewer_instruments,
            signal_ids,
            signal_labels,
        })
    }

    fn run_json(&mut self, book_depth: usize) -> Result<String> {
        let packets = self.replay.load_packets()?;
        let mut frames = Vec::new();
        let mut frame_index = 0usize;
        let mut event_loop = self.event_loop.clone();
        {
            let mut handler = SignalTraceReplayHandler {
                run: self,
                frames: &mut frames,
                frame_index: &mut frame_index,
                next_packet_index: 0,
                next_synthetic_packet_index: packets.len(),
                book_depth,
            };
            event_loop.run_replay(packets, &mut handler)?;
        }

        let output = SignalTraceOutput {
            schema_version: 1,
            viewer_instrument: self.viewer_instruments[0].to_string(),
            viewer_instruments: self
                .viewer_instruments
                .iter()
                .map(ToString::to_string)
                .collect(),
            start_ns: self.start_ns,
            end_ns: self.end_ns,
            start: timestamp_iso(self.start_ns),
            end: timestamp_iso(self.end_ns),
            book_depth,
            signals: self.trace_signals(),
            frames,
        };
        serde_json::to_string_pretty(&output).context("failed to serialize signal trace")
    }

    fn apply_packet_to_trace(
        &mut self,
        packet_index: usize,
        packet: MarketDataPacket,
        frames: &mut Vec<TraceFrame>,
        frame_index: &mut usize,
        book_depth: usize,
    ) {
        let packet_timestamp = packet.timestamp();
        let packet_update_count = packet.len();
        let packet_exchanges = packet_exchanges(&packet);
        let packet_instruments = packet_instruments(&packet);
        let packet_in_range = packet_timestamp >= self.start_ns && packet_timestamp < self.end_ns;

        for (packet_update_index, update) in packet.into_updates().into_iter().enumerate() {
            let timestamp_ns = update.timestamp();
            let update_in_range = timestamp_ns >= self.start_ns && timestamp_ns < self.end_ns;
            let trace_update = trace_update(&update);
            let cycles = self.market_data.on_update(update);
            let notifications = trace_cycle_notifications(&cycles);
            if update_in_range {
                frames.push(self.trace_frame(
                    *frame_index,
                    "market_update",
                    packet_index,
                    Some(packet_update_index),
                    packet_update_count,
                    timestamp_ns,
                    Some(trace_update),
                    notifications,
                    book_depth,
                ));
                *frame_index += 1;
            }
        }

        let notifications = trace_notifications(&self.market_data.on_before_end_of_packet());
        if packet_in_range {
            frames.push(self.trace_frame(
                *frame_index,
                "end_of_packet",
                packet_index,
                None,
                packet_update_count,
                packet_timestamp,
                Some(trace_end_of_packet_update(
                    packet_exchanges,
                    packet_instruments,
                )),
                notifications,
                book_depth,
            ));
            *frame_index += 1;
        }
        self.market_data.on_after_packet();
    }

    fn apply_time_clock_to_trace(
        &mut self,
        timestamp_ns: Timestamp,
        packet_index: usize,
        frames: &mut Vec<TraceFrame>,
        frame_index: &mut usize,
        book_depth: usize,
    ) {
        let mut notifications = trace_notifications(&self.market_data.on_time_clock(timestamp_ns));
        notifications.extend(trace_notifications(
            &self.market_data.on_before_end_of_packet(),
        ));
        if timestamp_ns >= self.start_ns && timestamp_ns < self.end_ns {
            frames.push(self.trace_frame(
                *frame_index,
                "end_of_packet",
                packet_index,
                None,
                0,
                timestamp_ns,
                Some(trace_time_clock_update()),
                notifications,
                book_depth,
            ));
            *frame_index += 1;
        }

        let mut cleanup_notifications = self.market_data.on_time_clock_cleanup();
        cleanup_notifications.extend(self.market_data.on_after_packet());
        drop(cleanup_notifications);
    }

    fn trace_frame(
        &self,
        index: usize,
        kind: &'static str,
        packet_index: usize,
        packet_update_index: Option<usize>,
        packet_update_count: usize,
        timestamp_ns: Timestamp,
        update: Option<TraceUpdate>,
        notifications: Vec<TraceNotification>,
        book_depth: usize,
    ) -> TraceFrame {
        let books = self.trace_books(book_depth);
        let book = books[0].clone();
        TraceFrame {
            index,
            kind,
            packet_index,
            packet_update_index,
            packet_update_count,
            timestamp_ns,
            timestamp: timestamp_iso(timestamp_ns),
            update,
            book,
            books,
            signals: trace_signal_snapshots(&self.market_data, &self.signal_ids),
            notifications,
        }
    }

    fn trace_books(&self, depth: usize) -> Vec<TraceBook> {
        let mut books_by_instrument = self.market_data.aggregate_books();
        self.viewer_instruments
            .iter()
            .map(|instrument| match books_by_instrument.remove(instrument) {
                Some(book) => trace_book_event(book, depth),
                None => empty_trace_book(instrument),
            })
            .collect()
    }

    fn trace_signals(&self) -> Vec<TraceSignal> {
        self.signal_ids
            .iter()
            .map(|id| TraceSignal {
                id: id.to_string(),
                label: self
                    .signal_labels
                    .get(id)
                    .cloned()
                    .unwrap_or_else(|| id.to_string()),
            })
            .collect()
    }
}

struct SignalTraceReplayHandler<'a> {
    run: &'a mut HistoricalSignalTraceRun,
    frames: &'a mut Vec<TraceFrame>,
    frame_index: &'a mut usize,
    next_packet_index: usize,
    next_synthetic_packet_index: usize,
    book_depth: usize,
}

impl EventLoopHandler for SignalTraceReplayHandler<'_> {
    type Error = anyhow::Error;

    fn on_clock_tick(&mut self, tick: ClockTick) -> Result<()> {
        if tick.time_clock {
            self.run.apply_time_clock_to_trace(
                tick.timestamp_ns,
                self.next_synthetic_packet_index,
                self.frames,
                self.frame_index,
                self.book_depth,
            );
            self.next_synthetic_packet_index = self.next_synthetic_packet_index.saturating_add(1);
        }
        Ok(())
    }

    fn on_market_data_packet(&mut self, packet: MarketDataPacket) -> Result<()> {
        let packet_index = self.next_packet_index;
        self.next_packet_index = self.next_packet_index.saturating_add(1);
        self.run.apply_packet_to_trace(
            packet_index,
            packet,
            self.frames,
            self.frame_index,
            self.book_depth,
        );
        Ok(())
    }
}

fn apply_packet_to_capture(
    packet: MarketDataPacket,
    market_data: &mut MarketDataEngine,
    data_capture: &mut DataCaptureProcess,
) {
    #[cfg(feature = "profiling")]
    let packet_start = data_capture.profile.enabled().then(Instant::now);
    for update in packet.into_updates() {
        #[cfg(feature = "profiling")]
        let market_data_start = data_capture.profile.enabled().then(Instant::now);
        let cycles = market_data.on_update(update);
        #[cfg(feature = "profiling")]
        {
            if let Some(market_data_start) = market_data_start {
                data_capture
                    .profile
                    .market_data_update
                    .record(market_data_start.elapsed());
            }
            data_capture.profile.cycles_seen += cycles.len() as u64;
        }
        #[cfg(feature = "profiling")]
        let capture_start = data_capture.profile.enabled().then(Instant::now);
        data_capture.on_market_data_update(&cycles, market_data);
        #[cfg(feature = "profiling")]
        if let Some(capture_start) = capture_start {
            data_capture
                .profile
                .capture_update
                .record(capture_start.elapsed());
        }
    }
    #[cfg(feature = "profiling")]
    if let Some(packet_start) = packet_start {
        data_capture
            .profile
            .packet_apply
            .record(packet_start.elapsed());
    }
}

fn finish_packet_capture(
    packet_timestamp: Timestamp,
    market_data: &mut MarketDataEngine,
    data_capture: &mut DataCaptureProcess,
) {
    run_before_end_of_packet_capture(market_data, data_capture);

    #[cfg(feature = "profiling")]
    let end_start = data_capture.profile.enabled().then(Instant::now);
    data_capture.on_end_of_packet(packet_timestamp, market_data);
    #[cfg(feature = "profiling")]
    if let Some(end_start) = end_start {
        data_capture
            .profile
            .end_of_packet
            .record(end_start.elapsed());
    }

    run_after_packet_capture(market_data, data_capture);
}

fn run_before_end_of_packet_capture(
    market_data: &mut MarketDataEngine,
    data_capture: &mut DataCaptureProcess,
) {
    #[cfg(feature = "profiling")]
    let before_start = data_capture.profile.enabled().then(Instant::now);
    let notifications = market_data.on_before_end_of_packet();
    #[cfg(feature = "profiling")]
    if let Some(before_start) = before_start {
        data_capture
            .profile
            .before_end_packet
            .record(before_start.elapsed());
    }

    #[cfg(feature = "profiling")]
    let capture_before_start = data_capture.profile.enabled().then(Instant::now);
    data_capture.on_market_data_before_end_of_packet(&notifications, market_data);
    #[cfg(feature = "profiling")]
    if let Some(capture_before_start) = capture_before_start {
        data_capture
            .profile
            .capture_before_end_packet
            .record(capture_before_start.elapsed());
    }
}

fn run_after_packet_capture(
    market_data: &mut MarketDataEngine,
    data_capture: &mut DataCaptureProcess,
) {
    #[cfg(feature = "profiling")]
    let after_start = data_capture.profile.enabled().then(Instant::now);
    let notifications = market_data.on_after_packet();
    #[cfg(feature = "profiling")]
    if let Some(after_start) = after_start {
        data_capture
            .profile
            .after_packet
            .record(after_start.elapsed());
    }

    #[cfg(feature = "profiling")]
    let capture_after_start = data_capture.profile.enabled().then(Instant::now);
    data_capture.on_market_data_after_packet(&notifications, market_data);
    #[cfg(feature = "profiling")]
    if let Some(capture_after_start) = capture_after_start {
        data_capture
            .profile
            .capture_after_packet
            .record(capture_after_start.elapsed());
    }
}

fn run_after_packet_capture_with_notifications(
    market_data: &mut MarketDataEngine,
    data_capture: &mut DataCaptureProcess,
    mut notifications: Vec<SignalNotification>,
) {
    #[cfg(feature = "profiling")]
    let after_start = data_capture.profile.enabled().then(Instant::now);
    notifications.extend(market_data.on_after_packet());
    #[cfg(feature = "profiling")]
    if let Some(after_start) = after_start {
        data_capture
            .profile
            .after_packet
            .record(after_start.elapsed());
    }

    #[cfg(feature = "profiling")]
    let capture_after_start = data_capture.profile.enabled().then(Instant::now);
    data_capture.on_market_data_after_packet(&notifications, market_data);
    #[cfg(feature = "profiling")]
    if let Some(capture_after_start) = capture_after_start {
        data_capture
            .profile
            .capture_after_packet
            .record(capture_after_start.elapsed());
    }
}

#[cfg(feature = "profiling")]
fn profiling_enabled_from_env() -> bool {
    let Some(value) = env::var_os("ALGO_MM_PROFILE") else {
        return false;
    };
    let value = value.to_string_lossy();
    !matches!(
        value.trim().to_ascii_lowercase().as_str(),
        "" | "0" | "false" | "off" | "no"
    )
}

#[cfg(feature = "profiling")]
fn write_profile_counter_line(output: &mut String, label: &str, counter: &TimedCounter) {
    writeln!(
        output,
        "  {label}: count={} total={} avg={}",
        counter.count,
        format_profile_duration(counter.total),
        counter
            .average_ns()
            .map(format_profile_ns)
            .unwrap_or_else(|| "n/a".to_owned())
    )
    .expect("write to string");
}

#[cfg(feature = "profiling")]
fn format_profile_duration(duration: Duration) -> String {
    format!("{:.3}ms", duration.as_secs_f64() * 1_000.0)
}

#[cfg(feature = "profiling")]
fn format_profile_ns(ns: u128) -> String {
    if ns >= 1_000_000 {
        format!("{:.3}ms", ns as f64 / 1_000_000.0)
    } else if ns >= 1_000 {
        format!("{:.3}us", ns as f64 / 1_000.0)
    } else {
        format!("{ns}ns")
    }
}

fn feed_instruments_from_config(
    config: &DataCaptureConfig,
) -> Result<std::collections::BTreeSet<InstrumentId>> {
    let mut instruments = std::collections::BTreeSet::new();
    for feed in &config.feeds {
        match feed.params.get("instrument") {
            Some(JsonValue::String(instrument)) => {
                instruments.insert(InstrumentId::from(instrument.as_str()));
            }
            Some(_) => bail!("feeds[].instrument must be a string"),
            None => bail!("feeds[] missing instrument"),
        }
    }
    if instruments.is_empty() {
        bail!("feeds[] must include at least one instrument");
    }
    Ok(instruments)
}

struct DataCaptureProcess {
    start_ns: Timestamp,
    end_ns: Timestamp,
    samplers: Vec<SamplerNode>,
    lookaheads: Vec<LookaheadNode>,
    time_lookahead_schedule: BTreeMap<Timestamp, Vec<LookaheadInstance>>,
    trade_count_lookaheads: EventClockLookaheadState,
    bbo_price_change_lookaheads: EventClockLookaheadState,
    bbo_quantity_change_lookaheads: EventClockLookaheadState,
    volume_lookahead_instances_by_instrument: BTreeMap<InstrumentId, Vec<LookaheadInstance>>,
    signal_lookahead_instances_by_clock_signal: BTreeMap<SignalId, Vec<LookaheadInstance>>,
    has_time_lookaheads: bool,
    has_trade_count_lookaheads: bool,
    has_bbo_price_change_lookaheads: bool,
    has_bbo_quantity_change_lookaheads: bool,
    has_volume_lookaheads: bool,
    has_signal_lookaheads: bool,
    bbo_by_instrument: BTreeMap<InstrumentId, CaptureBbo>,
    packet_bbo_price_change_instruments: BTreeSet<InstrumentId>,
    packet_bbo_quantity_change_instruments: BTreeSet<InstrumentId>,
    packet_dirty_signals: BTreeSet<SignalId>,
    signal_ids: Vec<SignalId>,
    columns: Vec<String>,
    rows: Vec<CaptureRow>,
    #[cfg(feature = "profiling")]
    profile: SignalDumpProfile,
}

struct CaptureRow {
    timestamp_ns: Timestamp,
    sampler_fired: Vec<bool>,
    signal_values: Vec<String>,
    lookahead_values: Vec<Option<String>>,
}

#[derive(Clone, Debug, PartialEq)]
struct CaptureBbo {
    bid: Option<(f64, f64)>,
    ask: Option<(f64, f64)>,
}

impl CaptureBbo {
    fn same_prices(&self, other: &Self) -> bool {
        self.bid.map(|(price, _)| price) == other.bid.map(|(price, _)| price)
            && self.ask.map(|(price, _)| price) == other.ask.map(|(price, _)| price)
    }

    fn best_price(&self, side: Side) -> Option<f64> {
        match side {
            Side::Buy => self.bid.map(|(price, _)| price),
            Side::Sell => self.ask.map(|(price, _)| price),
        }
    }

    fn has_level(&self) -> bool {
        self.bid.is_some() || self.ask.is_some()
    }
}

#[derive(Default)]
struct EventClockLookaheadState {
    clock_by_instrument: BTreeMap<InstrumentId, u64>,
    instances_by_instrument: BTreeMap<InstrumentId, Vec<LookaheadInstance>>,
}

impl EventClockLookaheadState {
    fn push(&mut self, instrument: InstrumentId, mut instance: LookaheadInstance) {
        let current = self
            .clock_by_instrument
            .get(&instrument)
            .copied()
            .unwrap_or(0);
        instance.activate_event_clock(current);
        let target = instance
            .event_clock_target()
            .expect("event-clock lookahead instance has target");
        let instances = self.instances_by_instrument.entry(instrument).or_default();
        let insert_at = instances
            .binary_search_by_key(&target, |existing| {
                existing
                    .event_clock_target()
                    .expect("event-clock queue contains event-clock instances")
            })
            .unwrap_or_else(|index| index);
        instances.insert(insert_at, instance);
    }

    fn advance(&mut self, instrument: InstrumentId) -> Vec<LookaheadInstance> {
        let current = self
            .clock_by_instrument
            .entry(instrument.clone())
            .and_modify(|value| *value = value.saturating_add(1))
            .or_insert(1);
        let current = *current;
        let Some(instances) = self.instances_by_instrument.get_mut(&instrument) else {
            return Vec::new();
        };
        let (fulfilled, remove_instrument) = {
            let Some(first) = instances.first() else {
                return Vec::new();
            };
            if first
                .event_clock_target()
                .expect("event-clock queue contains event-clock instances")
                > current
            {
                return Vec::new();
            }
            let fulfilled_count = instances.partition_point(|instance| {
                instance
                    .event_clock_target()
                    .expect("event-clock queue contains event-clock instances")
                    <= current
            });
            let fulfilled = instances.drain(..fulfilled_count).collect::<Vec<_>>();
            let remove_instrument = instances.is_empty();
            (fulfilled, remove_instrument)
        };
        if remove_instrument {
            self.instances_by_instrument.remove(&instrument);
        }
        fulfilled
    }
}

impl DataCaptureProcess {
    fn new(config: &DataCaptureConfig, start_ns: Timestamp, end_ns: Timestamp) -> Result<Self> {
        let samplers = config
            .samplers
            .iter()
            .map(SamplerNode::from_config)
            .collect::<Result<Vec<_>>>()?;
        if samplers.is_empty() {
            bail!("SignalDump requires at least one sampler");
        }

        let signals_by_id = config
            .signals
            .iter()
            .map(|signal| {
                let id = signal
                    .id
                    .clone()
                    .ok_or_else(|| anyhow!("validated signal missing id"))?;
                Ok((id, signal))
            })
            .collect::<Result<std::collections::BTreeMap<_, _>>>()?;
        let signal_ids = config.capture_signals.clone();
        let lookaheads = config
            .lookaheads
            .iter()
            .map(LookaheadNode::from_config)
            .collect::<Result<Vec<_>>>()?;
        let has_time_lookaheads = lookaheads
            .iter()
            .any(|lookahead| lookahead.kind() == LookaheadKind::Time);
        let has_trade_count_lookaheads = lookaheads
            .iter()
            .any(|lookahead| lookahead.kind() == LookaheadKind::TradeCount);
        let has_bbo_price_change_lookaheads = lookaheads
            .iter()
            .any(|lookahead| lookahead.kind() == LookaheadKind::BboPriceChange);
        let has_bbo_quantity_change_lookaheads = lookaheads
            .iter()
            .any(|lookahead| lookahead.kind() == LookaheadKind::BboQuantityChange);
        let has_volume_lookaheads = lookaheads
            .iter()
            .any(|lookahead| lookahead.kind() == LookaheadKind::Volume);
        let has_signal_lookaheads = lookaheads
            .iter()
            .any(|lookahead| lookahead.kind() == LookaheadKind::Signal);
        let mut columns = vec!["timestamp".to_owned()];
        columns.extend(samplers.iter().map(|sampler| sampler.id.clone()));
        for id in &signal_ids {
            let signal = signals_by_id
                .get(id)
                .ok_or_else(|| anyhow!("capture signal {id} is not defined"))?;
            columns.push(signal_column(signal));
        }
        columns.extend(lookaheads.iter().map(|lookahead| lookahead.id.clone()));

        Ok(Self {
            start_ns,
            end_ns,
            samplers,
            lookaheads,
            time_lookahead_schedule: BTreeMap::new(),
            trade_count_lookaheads: EventClockLookaheadState::default(),
            bbo_price_change_lookaheads: EventClockLookaheadState::default(),
            bbo_quantity_change_lookaheads: EventClockLookaheadState::default(),
            volume_lookahead_instances_by_instrument: BTreeMap::new(),
            signal_lookahead_instances_by_clock_signal: BTreeMap::new(),
            has_time_lookaheads,
            has_trade_count_lookaheads,
            has_bbo_price_change_lookaheads,
            has_bbo_quantity_change_lookaheads,
            has_volume_lookaheads,
            has_signal_lookaheads,
            bbo_by_instrument: BTreeMap::new(),
            packet_bbo_price_change_instruments: BTreeSet::new(),
            packet_bbo_quantity_change_instruments: BTreeSet::new(),
            packet_dirty_signals: BTreeSet::new(),
            signal_ids,
            columns,
            rows: Vec::new(),
            #[cfg(feature = "profiling")]
            profile: SignalDumpProfile::default(),
        })
    }

    #[cfg(feature = "profiling")]
    fn set_profiling_enabled(&mut self, enabled: bool) {
        self.profile.set_enabled(enabled);
    }

    fn on_market_data_update(
        &mut self,
        cycles: &[MarketDataEngineCycle],
        engine: &MarketDataEngine,
    ) {
        let Some(first_cycle) = cycles.first() else {
            return;
        };
        let timestamp_ns = first_cycle.timestamp();
        self.record_cycle_signal_notifications(cycles);
        #[cfg(feature = "profiling")]
        let lookahead_start = self.profile.enabled().then(Instant::now);
        self.fulfill_event_clock_lookaheads(cycles, engine);
        #[cfg(feature = "profiling")]
        if let Some(lookahead_start) = lookahead_start {
            self.profile
                .event_clock_lookaheads
                .record(lookahead_start.elapsed());
        }
        if timestamp_ns < self.start_ns || timestamp_ns >= self.end_ns {
            #[cfg(feature = "profiling")]
            let sampler_start = self.profile.enabled().then(Instant::now);
            for cycle in cycles {
                for sampler in &mut self.samplers {
                    sampler.on_market_data_cycle(cycle);
                }
            }
            #[cfg(feature = "profiling")]
            if let Some(sampler_start) = sampler_start {
                self.profile.sampler_cycle.record(sampler_start.elapsed());
            }
            return;
        }

        let mut sampler_fired = vec![false; self.samplers.len()];
        #[cfg(feature = "profiling")]
        let sampler_start = self.profile.enabled().then(Instant::now);
        for cycle in cycles {
            for (fired, sampler) in sampler_fired.iter_mut().zip(&mut self.samplers) {
                *fired |= sampler.on_market_data_cycle(cycle);
            }
        }
        #[cfg(feature = "profiling")]
        if let Some(sampler_start) = sampler_start {
            self.profile.sampler_cycle.record(sampler_start.elapsed());
        }
        if sampler_fired.iter().any(|fired| *fired) {
            self.append_row(timestamp_ns, sampler_fired, engine);
        }
    }

    fn on_end_of_packet(&mut self, timestamp_ns: Timestamp, engine: &MarketDataEngine) {
        let mut sampler_fired = vec![false; self.samplers.len()];
        self.update_end_of_packet_samplers(&mut sampler_fired, engine);
        if timestamp_ns < self.start_ns || timestamp_ns >= self.end_ns {
            return;
        }
        if sampler_fired.iter().any(|fired| *fired) {
            self.append_row(timestamp_ns, sampler_fired, engine);
        }
    }

    fn update_end_of_packet_samplers(
        &mut self,
        sampler_fired: &mut [bool],
        engine: &MarketDataEngine,
    ) {
        #[cfg(feature = "profiling")]
        let lookahead_start = self.profile.enabled().then(Instant::now);
        self.fulfill_signal_lookaheads(engine);
        #[cfg(feature = "profiling")]
        if let Some(lookahead_start) = lookahead_start {
            self.profile
                .signal_lookaheads
                .record(lookahead_start.elapsed());
        }
        #[cfg(feature = "profiling")]
        let sampler_start = self.profile.enabled().then(Instant::now);
        for (fired, sampler) in sampler_fired.iter_mut().zip(&mut self.samplers) {
            *fired |= sampler.on_end_of_packet(engine);
        }
        #[cfg(feature = "profiling")]
        if let Some(sampler_start) = sampler_start {
            self.profile
                .sampler_end_of_packet
                .record(sampler_start.elapsed());
        }
    }

    fn on_market_data_before_end_of_packet(
        &mut self,
        notifications: &[SignalNotification],
        engine: &MarketDataEngine,
    ) {
        self.record_signal_notifications(notifications);
        #[cfg(feature = "profiling")]
        let lookahead_start = self.profile.enabled().then(Instant::now);
        self.fulfill_signal_lookaheads(engine);
        #[cfg(feature = "profiling")]
        if let Some(lookahead_start) = lookahead_start {
            self.profile
                .signal_lookaheads
                .record(lookahead_start.elapsed());
        }
    }

    fn on_market_data_after_packet(
        &mut self,
        notifications: &[SignalNotification],
        engine: &MarketDataEngine,
    ) {
        self.record_signal_notifications(notifications);
        #[cfg(feature = "profiling")]
        let lookahead_start = self.profile.enabled().then(Instant::now);
        self.fulfill_signal_lookaheads(engine);
        #[cfg(feature = "profiling")]
        if let Some(lookahead_start) = lookahead_start {
            self.profile
                .signal_lookaheads
                .record(lookahead_start.elapsed());
        }
        self.packet_dirty_signals.clear();
        self.packet_bbo_price_change_instruments.clear();
        self.packet_bbo_quantity_change_instruments.clear();
    }

    fn on_clock_tick(&mut self, tick: ClockTick, engine: &mut MarketDataEngine) {
        #[cfg(feature = "profiling")]
        let start = self.profile.enabled().then(Instant::now);

        self.fulfill_time_lookaheads_before(tick.timestamp_ns, engine);

        let mut sampler_fired = vec![false; self.samplers.len()];
        for sampler_index in tick.timer_tokens {
            if let Some(fired) = sampler_fired.get_mut(sampler_index) {
                *fired = true;
            }
        }
        if tick.time_clock {
            let notifications = engine.on_time_clock(tick.timestamp_ns);
            self.record_signal_notifications(&notifications);
            run_before_end_of_packet_capture(engine, self);
            self.update_end_of_packet_samplers(&mut sampler_fired, engine);
        }
        if tick.timestamp_ns >= self.start_ns
            && tick.timestamp_ns < self.end_ns
            && sampler_fired.iter().any(|fired| *fired)
        {
            self.append_row(tick.timestamp_ns, sampler_fired, engine);
        }
        if tick.time_clock {
            let cleanup_notifications = engine.on_time_clock_cleanup();
            run_after_packet_capture_with_notifications(engine, self, cleanup_notifications);
        }
        self.fulfill_time_lookaheads_at(tick.timestamp_ns, engine);

        #[cfg(feature = "profiling")]
        if let Some(start) = start {
            self.profile.clock_samples.record(start.elapsed());
        }
    }

    fn fulfill_time_lookaheads_before(
        &mut self,
        timestamp_ns: Timestamp,
        engine: &MarketDataEngine,
    ) {
        self.fulfill_time_lookaheads_until(timestamp_ns, false, engine);
    }

    fn fulfill_time_lookaheads_at(&mut self, timestamp_ns: Timestamp, engine: &MarketDataEngine) {
        self.fulfill_time_lookaheads_until(timestamp_ns, true, engine);
    }

    fn fulfill_remaining_time_lookaheads(&mut self, engine: &MarketDataEngine) {
        self.fulfill_time_lookaheads_until(self.end_ns, false, engine);
    }

    fn fulfill_time_lookaheads_until(
        &mut self,
        cutoff_ns: Timestamp,
        include_cutoff: bool,
        engine: &MarketDataEngine,
    ) {
        if !self.has_time_lookaheads || self.time_lookahead_schedule.is_empty() {
            return;
        }
        #[cfg(feature = "profiling")]
        let start = self.profile.enabled().then(Instant::now);
        let mut fulfilled = Vec::new();
        while let Some(target_ns) = self.time_lookahead_schedule.keys().next().copied() {
            let is_due = if include_cutoff {
                target_ns <= cutoff_ns
            } else {
                target_ns < cutoff_ns
            };
            if !is_due {
                break;
            }
            let mut instances = self
                .time_lookahead_schedule
                .remove(&target_ns)
                .expect("scheduled time lookahead key exists");
            fulfilled.append(&mut instances);
        }
        self.fulfill_lookaheads(fulfilled, engine);
        #[cfg(feature = "profiling")]
        if let Some(start) = start {
            self.profile.time_lookaheads.record(start.elapsed());
        }
    }

    fn fulfill_event_clock_lookaheads(
        &mut self,
        cycles: &[MarketDataEngineCycle],
        engine: &MarketDataEngine,
    ) {
        if !self.has_trade_count_lookaheads
            && !self.has_bbo_price_change_lookaheads
            && !self.has_bbo_quantity_change_lookaheads
            && !self.has_volume_lookaheads
        {
            return;
        }
        for cycle in cycles {
            self.fulfill_trade_count_lookaheads(cycle, engine);
            self.fulfill_bbo_change_lookaheads(cycle, engine);
            self.fulfill_volume_lookaheads(cycle, engine);
        }
    }

    fn fulfill_trade_count_lookaheads(
        &mut self,
        cycle: &MarketDataEngineCycle,
        engine: &MarketDataEngine,
    ) {
        if !self.has_trade_count_lookaheads {
            return;
        }
        let MarketDataEngineCycle::Trade { update, .. } = cycle else {
            return;
        };
        let fulfilled = self
            .trade_count_lookaheads
            .advance(update.feed.instrument().clone());
        self.fulfill_lookaheads(fulfilled, engine);
    }

    fn fulfill_bbo_change_lookaheads(
        &mut self,
        cycle: &MarketDataEngineCycle,
        engine: &MarketDataEngine,
    ) {
        if !self.has_bbo_price_change_lookaheads && !self.has_bbo_quantity_change_lookaheads {
            return;
        }
        let MarketDataEngineCycle::Book { update, .. } = cycle else {
            return;
        };
        if update.is_synthetic {
            return;
        }

        let bbo = CaptureBbo {
            bid: update
                .feed
                .best_bid()
                .map(|level| (level.price, level.quantity)),
            ask: update
                .feed
                .best_ask()
                .map(|level| (level.price, level.quantity)),
        };
        let instrument = update.feed.instrument().clone();
        let previous = self
            .bbo_by_instrument
            .insert(instrument.clone(), bbo.clone());
        let price_changed = previous
            .as_ref()
            .map(|last| !last.same_prices(&bbo))
            .unwrap_or(true);
        let quantity_changed = update
            .update
            .as_ref()
            .map(|book_update| {
                book_update.qty_before != book_update.qty_after
                    && (book_update.level == Some(0)
                        || previous
                            .as_ref()
                            .and_then(|last| last.best_price(book_update.side))
                            == Some(book_update.price)
                        || bbo.best_price(book_update.side) == Some(book_update.price))
            })
            .unwrap_or_else(|| previous.is_none() && bbo.has_level());

        if self.has_bbo_price_change_lookaheads
            && price_changed
            && self
                .packet_bbo_price_change_instruments
                .insert(instrument.clone())
        {
            let fulfilled = self.bbo_price_change_lookaheads.advance(instrument.clone());
            self.fulfill_lookaheads(fulfilled, engine);
        }
        if self.has_bbo_quantity_change_lookaheads
            && quantity_changed
            && self
                .packet_bbo_quantity_change_instruments
                .insert(instrument.clone())
        {
            let fulfilled = self.bbo_quantity_change_lookaheads.advance(instrument);
            self.fulfill_lookaheads(fulfilled, engine);
        }
    }

    fn fulfill_volume_lookaheads(
        &mut self,
        cycle: &MarketDataEngineCycle,
        engine: &MarketDataEngine,
    ) {
        if !self.has_volume_lookaheads {
            return;
        }
        let MarketDataEngineCycle::Trade { update, .. } = cycle else {
            return;
        };
        let instrument = update.feed.instrument().clone();
        let Some(mut instances) = self
            .volume_lookahead_instances_by_instrument
            .remove(&instrument)
        else {
            return;
        };
        let fulfilled = Self::take_matching_lookaheads(&mut instances, |instance| {
            instance.on_volume_trade(update.update.size)
        });
        if !instances.is_empty() {
            self.volume_lookahead_instances_by_instrument
                .insert(instrument, instances);
        }
        self.fulfill_lookaheads(fulfilled, engine);
    }

    fn fulfill_signal_lookaheads(&mut self, engine: &MarketDataEngine) {
        if !self.has_signal_lookaheads || self.signal_lookahead_instances_by_clock_signal.is_empty()
        {
            return;
        }
        let dirty_clock_signals = self
            .packet_dirty_signals
            .iter()
            .filter(|signal| {
                self.signal_lookahead_instances_by_clock_signal
                    .contains_key(*signal)
            })
            .cloned()
            .collect::<Vec<_>>();
        for clock_signal in dirty_clock_signals {
            let mut instances = self
                .signal_lookahead_instances_by_clock_signal
                .remove(&clock_signal)
                .expect("dirty clock signal has pending signal lookaheads");
            let fulfilled = Self::take_matching_lookaheads(&mut instances, |instance| {
                instance.on_end_of_packet(engine)
            });
            if !instances.is_empty() {
                self.signal_lookahead_instances_by_clock_signal
                    .insert(clock_signal, instances);
            }
            self.fulfill_lookaheads(fulfilled, engine);
        }
    }

    fn take_matching_lookaheads(
        instances: &mut Vec<LookaheadInstance>,
        mut should_fulfill: impl FnMut(&mut LookaheadInstance) -> bool,
    ) -> Vec<LookaheadInstance> {
        let mut fulfilled = Vec::new();
        let mut remaining = Vec::with_capacity(instances.len());
        for mut instance in std::mem::take(instances) {
            if should_fulfill(&mut instance) {
                fulfilled.push(instance);
            } else {
                remaining.push(instance);
            }
        }
        *instances = remaining;
        fulfilled
    }

    fn fulfill_lookaheads(&mut self, instances: Vec<LookaheadInstance>, engine: &MarketDataEngine) {
        for instance in instances {
            self.fulfill_lookahead(instance, engine);
        }
    }

    fn fulfill_lookahead(&mut self, instance: LookaheadInstance, engine: &MarketDataEngine) {
        let value = formatted_signal_snapshot(engine, &instance.signal);
        if let Some(row) = self.rows.get_mut(instance.row_index)
            && let Some(column) = row.lookahead_values.get_mut(instance.lookahead_index)
        {
            *column = Some(value);
        }
    }

    fn record_cycle_signal_notifications(&mut self, cycles: &[MarketDataEngineCycle]) {
        self.record_signal_notifications(
            &cycles
                .iter()
                .flat_map(MarketDataEngineCycle::signal_notifications)
                .cloned()
                .collect::<Vec<_>>(),
        );
    }

    fn record_signal_notifications(&mut self, notifications: &[SignalNotification]) {
        for notification in notifications {
            if notification.update.value_dirty || notification.update.validity_changed {
                self.packet_dirty_signals.insert(notification.id.clone());
            }
        }
    }

    fn append_row(
        &mut self,
        timestamp_ns: Timestamp,
        sampler_fired: Vec<bool>,
        engine: &MarketDataEngine,
    ) {
        #[cfg(feature = "profiling")]
        let start = self.profile.enabled().then(Instant::now);
        let row_index = self.rows.len();
        #[cfg(feature = "profiling")]
        let signal_start = self.profile.enabled().then(Instant::now);
        let signal_values = self
            .signal_ids
            .iter()
            .map(|id| formatted_signal_snapshot(engine, id))
            .collect();
        #[cfg(feature = "profiling")]
        if let Some(signal_start) = signal_start {
            self.profile
                .row_signal_snapshots
                .record(signal_start.elapsed());
        }
        self.rows.push(CaptureRow {
            timestamp_ns,
            sampler_fired,
            signal_values,
            lookahead_values: vec![None; self.lookaheads.len()],
        });
        #[cfg(feature = "profiling")]
        let instantiate_start = self.profile.enabled().then(Instant::now);
        for (lookahead_index, lookahead) in self.lookaheads.iter().enumerate() {
            if let Some(instance) = lookahead.instantiate(
                row_index,
                lookahead_index,
                timestamp_ns,
                engine,
                self.end_ns,
            ) {
                #[cfg(feature = "profiling")]
                {
                    self.profile.lookahead_instances_created += 1;
                }
                match instance.kind() {
                    LookaheadKind::Time => {
                        let target_ns = instance
                            .time_target()
                            .expect("time lookahead instance has target timestamp");
                        self.time_lookahead_schedule
                            .entry(target_ns)
                            .or_default()
                            .push(instance);
                    }
                    LookaheadKind::TradeCount => {
                        let instrument = instance
                            .event_clock_instrument()
                            .expect("event-clock lookahead instance has instrument")
                            .clone();
                        self.trade_count_lookaheads.push(instrument, instance);
                    }
                    LookaheadKind::BboPriceChange => {
                        let instrument = instance
                            .event_clock_instrument()
                            .expect("event-clock lookahead instance has instrument")
                            .clone();
                        self.bbo_price_change_lookaheads.push(instrument, instance);
                    }
                    LookaheadKind::BboQuantityChange => {
                        let instrument = instance
                            .event_clock_instrument()
                            .expect("event-clock lookahead instance has instrument")
                            .clone();
                        self.bbo_quantity_change_lookaheads
                            .push(instrument, instance);
                    }
                    LookaheadKind::Volume => {
                        let instrument = instance
                            .volume_instrument()
                            .expect("volume lookahead instance has instrument")
                            .clone();
                        self.volume_lookahead_instances_by_instrument
                            .entry(instrument)
                            .or_default()
                            .push(instance);
                    }
                    LookaheadKind::Signal => {
                        let clock_signal = instance
                            .signal_clock_signal()
                            .expect("signal lookahead instance has clock signal")
                            .clone();
                        self.signal_lookahead_instances_by_clock_signal
                            .entry(clock_signal)
                            .or_default()
                            .push(instance);
                    }
                }
            }
        }
        #[cfg(feature = "profiling")]
        if let Some(instantiate_start) = instantiate_start {
            self.profile
                .lookahead_instantiate
                .record(instantiate_start.elapsed());
        }
        #[cfg(feature = "profiling")]
        {
            self.profile.rows_emitted += 1;
            if let Some(start) = start {
                self.profile.append_rows.record(start.elapsed());
            }
        }
    }

    #[cfg_attr(feature = "profiling", allow(dead_code))]
    fn to_csv(&self) -> String {
        let mut rows = Vec::with_capacity(self.rows.len() + 1);
        rows.push(self.columns.join(","));
        rows.extend(self.rows.iter().map(CaptureRow::to_csv));
        rows.join("\n") + "\n"
    }

    #[cfg(feature = "profiling")]
    fn to_csv_profiled(&mut self) -> String {
        let start = self.profile.enabled().then(Instant::now);
        let mut rows = Vec::with_capacity(self.rows.len() + 1);
        rows.push(self.columns.join(","));
        for row in &self.rows {
            let row_start = self.profile.enabled().then(Instant::now);
            rows.push(row.to_csv());
            if let Some(row_start) = row_start {
                self.profile.csv_rows.record(row_start.elapsed());
            }
        }
        let csv = rows.join("\n") + "\n";
        if let Some(start) = start {
            self.profile.csv_total.record(start.elapsed());
        }
        csv
    }
}

impl CaptureRow {
    fn to_csv(&self) -> String {
        let mut columns = vec![self.timestamp_ns.to_string()];
        columns.extend(
            self.sampler_fired
                .iter()
                .map(|fired| if *fired { "1" } else { "0" }.to_owned()),
        );
        columns.extend(self.signal_values.iter().cloned());
        columns.extend(
            self.lookahead_values
                .iter()
                .map(|value| value.clone().unwrap_or_default()),
        );
        columns.join(",")
    }
}

fn signal_column(signal: &algo_mm_config::SignalConfig) -> String {
    if signal.signal_type.as_deref() == Some("BookField") {
        let side = signal.params.get("side").and_then(JsonValue::as_str);
        let field = signal.params.get("field").and_then(JsonValue::as_str);
        let level = signal.params.get("level").and_then(JsonValue::as_u64);
        if let (Some(side), Some(field), Some(level)) = (side, field, level) {
            return format!("best_{side}_{field}_{level}");
        }
    }
    if signal.signal_type.as_deref() == Some("BlockchainAttr") {
        if let Some(attr) = signal.params.get("attr").and_then(JsonValue::as_str) {
            return match attr {
                "BlockNumber" => "block_number".to_owned(),
                "TransactionIndex" => "transaction_index".to_owned(),
                "LogIndex" => "log_index".to_owned(),
                "TransactionHash" => "transaction_hash".to_owned(),
                _ => signal
                    .id
                    .as_ref()
                    .map(ToString::to_string)
                    .unwrap_or_else(|| "signal".to_owned()),
            };
        }
    }
    if signal.signal_type.as_deref() == Some("TradeAttrImpulse") {
        if let Some(attr) = signal.params.get("attr").and_then(JsonValue::as_str) {
            return match attr {
                "side" => "trade_side".to_owned(),
                "price" => "trade_price".to_owned(),
                "quantity" => "trade_quantity".to_owned(),
                "signed_quantity" => "trade_signed_quantity".to_owned(),
                _ => signal
                    .id
                    .as_ref()
                    .map(ToString::to_string)
                    .unwrap_or_else(|| "signal".to_owned()),
            };
        }
    }
    if signal.signal_type.as_deref() == Some("TradePacketAccumulatorImpulse") {
        if let Some(attr) = signal.params.get("attr").and_then(JsonValue::as_str) {
            return match attr {
                "count" => "trade_packet_count".to_owned(),
                "quantity" => "trade_packet_quantity".to_owned(),
                "signed_quantity" => "trade_packet_signed_quantity".to_owned(),
                "average_price" => "trade_packet_average_price".to_owned(),
                _ => signal
                    .id
                    .as_ref()
                    .map(ToString::to_string)
                    .unwrap_or_else(|| "signal".to_owned()),
            };
        }
    }

    signal
        .id
        .as_ref()
        .map(ToString::to_string)
        .unwrap_or_else(|| "signal".to_owned())
}

fn signal_labels_from_config(config: &DataCaptureConfig) -> BTreeMap<SignalId, String> {
    config
        .signals
        .iter()
        .filter_map(|signal| {
            signal
                .id
                .as_ref()
                .map(|id| (id.clone(), trace_signal_label(signal)))
        })
        .collect()
}

fn trace_signal_label(signal: &algo_mm_config::SignalConfig) -> String {
    let signal_type = signal.signal_type.as_deref().unwrap_or("Signal");
    let instrument = signal
        .params
        .get("instrument")
        .and_then(JsonValue::as_str)
        .unwrap_or("");
    match signal_type {
        "PriceForSize" => {
            let target_qty = signal
                .params
                .get("target_qty")
                .map(json_label_value)
                .unwrap_or_else(|| "?".to_owned());
            let metric = signal
                .params
                .get("metric")
                .and_then(JsonValue::as_str)
                .unwrap_or("mean");
            format!("PriceForSize({instrument}, target_qty={target_qty}, metric={metric})")
        }
        "PriceForNotional" => {
            let target_notional = signal
                .params
                .get("target_notional")
                .map(json_label_value)
                .unwrap_or_else(|| "?".to_owned());
            let metric = signal
                .params
                .get("metric")
                .and_then(JsonValue::as_str)
                .unwrap_or("mean");
            format!(
                "PriceForNotional({instrument}, target_notional={target_notional}, metric={metric})"
            )
        }
        "Midpoint" if !instrument.is_empty() => format!("Midpoint({instrument})"),
        _ => signal_column(signal),
    }
}

fn json_label_value(value: &JsonValue) -> String {
    match value {
        JsonValue::String(value) => value.clone(),
        JsonValue::Number(value) => value.to_string(),
        JsonValue::Bool(value) => value.to_string(),
        JsonValue::Null => "null".to_owned(),
        JsonValue::Array(_) | JsonValue::Object(_) => value.to_string(),
    }
}

fn trace_update(update: &MarketDataUpdate) -> TraceUpdate {
    let book_update = update.as_book_update();
    let order_update = update.as_order_book_update();
    let trade_update = update.as_trade_update();
    let update_type = if update.as_book_snapshot().is_some() {
        "book_snapshot"
    } else if trade_update.is_some() && book_update.is_some() {
        "trade_order"
    } else if trade_update.is_some() {
        "trade"
    } else if order_update.is_some() {
        "order_book"
    } else if book_update.is_some() {
        "book"
    } else {
        "other"
    };

    TraceUpdate {
        update_type: update_type.to_owned(),
        instrument: Some(update.instrument().to_string()),
        source_event_type: Some(format!("{:?}", update.header.source_event_type)),
        packet_exchanges: None,
        packet_instruments: None,
        side: book_update.map(|update| side_text(update.side)),
        price: book_update.map(|update| update.price),
        qty_before: book_update.map(|update| update.qty_before),
        qty_after: book_update.map(|update| update.qty_after),
        level: book_update.and_then(|update| update.level),
        order_id: order_update.map(|update| update.order_id.to_string()),
        order_qty_after: order_update.map(|update| update.order_qty_after),
        trade_side: trade_update.map(|update| side_text(update.side)),
        trade_price: trade_update.map(|update| update.price),
        trade_quantity: trade_update.map(|update| update.size),
    }
}

fn trace_end_of_packet_update(
    packet_exchanges: Vec<String>,
    packet_instruments: Vec<String>,
) -> TraceUpdate {
    TraceUpdate {
        update_type: "end_of_packet".to_owned(),
        instrument: None,
        source_event_type: None,
        packet_exchanges: Some(packet_exchanges),
        packet_instruments: Some(packet_instruments),
        side: None,
        price: None,
        qty_before: None,
        qty_after: None,
        level: None,
        order_id: None,
        order_qty_after: None,
        trade_side: None,
        trade_price: None,
        trade_quantity: None,
    }
}

fn trace_time_clock_update() -> TraceUpdate {
    TraceUpdate {
        update_type: "time_clock".to_owned(),
        instrument: None,
        source_event_type: None,
        packet_exchanges: None,
        packet_instruments: None,
        side: None,
        price: None,
        qty_before: None,
        qty_after: None,
        level: None,
        order_id: None,
        order_qty_after: None,
        trade_side: None,
        trade_price: None,
        trade_quantity: None,
    }
}

fn packet_exchanges(packet: &MarketDataPacket) -> Vec<String> {
    packet
        .updates()
        .iter()
        .map(|update| trace_source_exchange(&update.header.source_exchange))
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

fn packet_instruments(packet: &MarketDataPacket) -> Vec<String> {
    packet
        .updates()
        .iter()
        .map(|update| update.instrument().to_string())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

fn trace_source_exchange(exchange: &SourceExchange) -> String {
    match exchange {
        SourceExchange::Binance => "BINANCE".to_owned(),
        SourceExchange::Bybit => "BYBIT".to_owned(),
        SourceExchange::Coinbase => "COINBASE".to_owned(),
        SourceExchange::Hyperliquid => "HYPERLIQUID".to_owned(),
        SourceExchange::Kuru => "KURU".to_owned(),
        SourceExchange::Lighter => "LIGHTER".to_owned(),
        SourceExchange::Okx => "OKX".to_owned(),
        SourceExchange::Perpl => "PERPL".to_owned(),
        SourceExchange::Other(value) if value.is_empty() => "UNKNOWN".to_owned(),
        SourceExchange::Other(value) => value.clone(),
    }
}

fn empty_trace_book(instrument: &InstrumentId) -> TraceBook {
    TraceBook {
        instrument: instrument.to_string(),
        bids: Vec::new(),
        asks: Vec::new(),
        best_bid: None,
        best_ask: None,
    }
}

fn trace_book_event(book: BookEvent, depth: usize) -> TraceBook {
    let bids = book
        .bids
        .iter()
        .take(depth)
        .map(trace_book_level)
        .collect::<Vec<_>>();
    let asks = book
        .asks
        .iter()
        .take(depth)
        .map(trace_book_level)
        .collect::<Vec<_>>();
    TraceBook {
        instrument: book.instrument.to_string(),
        best_bid: bids.first().cloned(),
        best_ask: asks.first().cloned(),
        bids,
        asks,
    }
}

fn trace_book_level(level: &BookLevel) -> TraceBookLevel {
    TraceBookLevel {
        price: level.price,
        quantity: level.quantity,
    }
}

fn trace_signal_snapshots(
    engine: &MarketDataEngine,
    signal_ids: &[SignalId],
) -> BTreeMap<String, TraceSignalSnapshot> {
    signal_ids
        .iter()
        .map(|id| {
            (
                id.to_string(),
                trace_signal_snapshot(engine.signal_snapshot(id)),
            )
        })
        .collect()
}

fn trace_signal_snapshot(snapshot: Option<SignalSnapshot>) -> TraceSignalSnapshot {
    match snapshot {
        Some(snapshot) if snapshot.is_valid => TraceSignalSnapshot {
            is_valid: true,
            formatted: format_signal_value(&snapshot.value),
            value: signal_value_json(&snapshot.value),
        },
        Some(_) | None => TraceSignalSnapshot {
            is_valid: false,
            formatted: String::new(),
            value: JsonValue::Null,
        },
    }
}

fn signal_value_json(value: &SignalValue) -> JsonValue {
    match value {
        SignalValue::Number(value) => json!(value),
        SignalValue::Integer(value) => json!(value.to_string()),
        SignalValue::Text(value) => json!(value),
    }
}

fn trace_cycle_notifications(cycles: &[MarketDataEngineCycle]) -> Vec<TraceNotification> {
    cycles
        .iter()
        .flat_map(MarketDataEngineCycle::signal_notifications)
        .map(trace_notification)
        .collect()
}

fn trace_notifications(notifications: &[SignalNotification]) -> Vec<TraceNotification> {
    notifications.iter().map(trace_notification).collect()
}

fn trace_notification(notification: &SignalNotification) -> TraceNotification {
    TraceNotification {
        id: notification.id.to_string(),
        value_dirty: notification.update.value_dirty,
        validity_changed: notification.update.validity_changed,
    }
}

fn side_text(side: Side) -> &'static str {
    match side {
        Side::Buy => "buy",
        Side::Sell => "sell",
    }
}

fn timestamp_iso(timestamp_ns: Timestamp) -> String {
    let seconds = (timestamp_ns / 1_000_000_000) as i64;
    let nanos = (timestamp_ns % 1_000_000_000) as u32;
    DateTime::<Utc>::from_timestamp(seconds, nanos)
        .map(|timestamp| timestamp.to_rfc3339_opts(SecondsFormat::Nanos, true))
        .unwrap_or_else(|| timestamp_ns.to_string())
}

fn format_signal_value(value: &SignalValue) -> String {
    match value {
        SignalValue::Number(value) => format!("{value:.6}"),
        SignalValue::Integer(value) => value.to_string(),
        SignalValue::Text(value) => value.clone(),
    }
}

fn formatted_signal_snapshot(engine: &MarketDataEngine, id: &SignalId) -> String {
    engine
        .signal_snapshot(id)
        .filter(|snapshot| snapshot.is_valid)
        .map(|snapshot| format_signal_value(&snapshot.value))
        .unwrap_or_default()
}

fn init_ns_from_config(config: &DataCaptureConfig, start_ns: Timestamp) -> Result<Timestamp> {
    match config.init_ts.as_ref() {
        Some(value) => required_timestamp_ns(Some(value), "init_ts"),
        None => Ok(start_ns.saturating_sub(DEFAULT_INIT_LOOKBACK_NS)),
    }
}

fn required_timestamp_ns(value: Option<&JsonValue>, field: &str) -> Result<Timestamp> {
    let value = value.ok_or_else(|| anyhow!("{field} is required"))?;
    match value {
        JsonValue::Number(number) => {
            if let Some(value) = number.as_u64() {
                Ok(value)
            } else if let Some(value) = number.as_i64() {
                Timestamp::try_from(value).with_context(|| format!("{field} must be non-negative"))
            } else {
                bail!("{field} must be an integer nanosecond timestamp")
            }
        }
        JsonValue::String(value) => parse_timestamp_ns(value),
        _ => bail!("{field} must be an integer nanosecond timestamp or RFC3339 string"),
    }
}

fn parse_timestamp_ns(value: &str) -> Result<Timestamp> {
    let mut normalized = value.replace(" GMT", "Z");
    if normalized.ends_with('Z') {
        normalized.truncate(normalized.len() - 1);
        normalized.push_str("+00:00");
    }
    let parsed = DateTime::parse_from_rfc3339(&normalized)
        .with_context(|| format!("invalid timestamp {value}"))?;
    let timestamp_ns = parsed
        .timestamp_nanos_opt()
        .ok_or_else(|| anyhow!("timestamp out of range: {value}"))?;
    Timestamp::try_from(timestamp_ns)
        .with_context(|| format!("timestamp must be non-negative: {value}"))
}

#[cfg(test)]
mod tests;
