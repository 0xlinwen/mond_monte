#[path = "signal_dump/lookaheads.rs"]
mod lookaheads;
#[path = "signal_dump/samplers.rs"]
mod samplers;

use algo_mm_config::DataCaptureConfig;
use algo_mm_core::{InstrumentId, SignalId, Timestamp};
use algo_mm_historical_data::replay::{HistoricalMarketDataReader, HistoricalReplayRun};
use algo_mm_strategy::{MarketDataEngine, MarketDataEngineCycle, MarketDataPacket};
#[cfg(feature = "profiling")]
use algo_mm_valuation::TimedCounter;
use algo_mm_valuation::{SignalNotification, SignalRegistry, SignalValue};
use anyhow::{Context, Result, anyhow, bail};
use chrono::DateTime;
use lookaheads::{LookaheadInstance, LookaheadNode, MarketUpdateMatch};
use samplers::SamplerNode;
use serde_json::Value as JsonValue;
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

const SIGNAL_CAPTURE_ROOT_ENV: &str = "SIGNAL_CAPTURE_ROOT";

fn main() -> Result<()> {
    dotenvy::dotenv().ok();

    let args = Args::parse(env::args().skip(1))?;
    let spec_json = args.read_spec()?;
    let config = DataCaptureConfig::from_json(&spec_json)?;
    let output_path = resolve_output_path(args.output_path, &config)?;

    let mut run =
        HistoricalSignalDumpRun::new(config, args.market_data_root, args.market_data_config)?;
    let csv = run.run_csv()?;
    #[cfg(feature = "profiling")]
    if let Some(summary) = run.profiling_summary() {
        eprintln!("{summary}");
    }
    create_output_parent(&output_path)?;
    fs::write(&output_path, csv)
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
                "--help" | "-h" => {
                    print_usage();
                    std::process::exit(0);
                }
                other => bail!("unknown argument {other}"),
            }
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
        "usage: signal_dump [--spec <PATH>] [--output-path <PATH>] [--market-data-root <PATH>] [--market-data-config <PATH>]"
    );
}

struct HistoricalSignalDumpRun {
    replay: HistoricalReplayRun,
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
    market_update_lookaheads: TimedCounter,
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
            "market_update_lookaheads",
            &self.market_update_lookaheads,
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
        let init_ns = match config.init_ts.as_ref() {
            Some(value) => required_timestamp_ns(Some(value), "init_ts")?,
            None => start_ns,
        };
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

        Ok(Self {
            replay,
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
        let mut iter = packets.into_iter().peekable();
        while let Some(packet) = iter.next() {
            let packet_timestamp = packet.timestamp();
            self.data_capture
                .emit_clock_samples_before(packet_timestamp, &self.market_data);
            self.data_capture
                .fulfill_time_lookaheads_before(packet_timestamp, &self.market_data);
            apply_packet_to_capture(packet, &mut self.market_data, &mut self.data_capture);
            finish_packet_capture(
                packet_timestamp,
                &mut self.market_data,
                &mut self.data_capture,
            );

            while iter
                .peek()
                .is_some_and(|next| next.timestamp() == packet_timestamp)
            {
                let packet = iter.next().expect("peeked packet is present");
                apply_packet_to_capture(packet, &mut self.market_data, &mut self.data_capture);
                finish_packet_capture(
                    packet_timestamp,
                    &mut self.market_data,
                    &mut self.data_capture,
                );
            }
            self.data_capture
                .emit_clock_samples_at(packet_timestamp, &self.market_data);
            self.data_capture
                .fulfill_time_lookaheads_at(packet_timestamp, &self.market_data);
        }
        self.data_capture
            .emit_remaining_clock_samples(&self.market_data);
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
    clock_samplers: Vec<ClockSamplerRuntime>,
    lookaheads: Vec<LookaheadNode>,
    lookahead_instances: Vec<LookaheadInstance>,
    bbo_by_instrument: BTreeMap<InstrumentId, CaptureBbo>,
    packet_dirty_signals: BTreeSet<SignalId>,
    signal_ids: Vec<SignalId>,
    columns: Vec<String>,
    rows: Vec<CaptureRow>,
    #[cfg(feature = "profiling")]
    profile: SignalDumpProfile,
}

struct ClockSamplerRuntime {
    sampler_index: usize,
    interval_ns: Timestamp,
    next_timestamp_ns: Timestamp,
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
        let clock_samplers = samplers
            .iter()
            .enumerate()
            .filter_map(|(sampler_index, sampler)| {
                sampler
                    .clock_interval_ns()
                    .map(|interval_ns| ClockSamplerRuntime {
                        sampler_index,
                        interval_ns,
                        next_timestamp_ns: first_clock_tick_after(start_ns, interval_ns),
                    })
            })
            .collect::<Vec<_>>();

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
            clock_samplers,
            lookaheads,
            lookahead_instances: Vec::new(),
            bbo_by_instrument: BTreeMap::new(),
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
        self.fulfill_market_update_lookaheads(cycles, engine);
        #[cfg(feature = "profiling")]
        if let Some(lookahead_start) = lookahead_start {
            self.profile
                .market_update_lookaheads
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
        #[cfg(feature = "profiling")]
        let lookahead_start = self.profile.enabled().then(Instant::now);
        self.fulfill_signal_lookaheads(engine);
        #[cfg(feature = "profiling")]
        if let Some(lookahead_start) = lookahead_start {
            self.profile
                .signal_lookaheads
                .record(lookahead_start.elapsed());
        }
        let mut sampler_fired = Vec::with_capacity(self.samplers.len());
        #[cfg(feature = "profiling")]
        let sampler_start = self.profile.enabled().then(Instant::now);
        for sampler in &mut self.samplers {
            sampler_fired.push(sampler.on_end_of_packet(engine));
        }
        #[cfg(feature = "profiling")]
        if let Some(sampler_start) = sampler_start {
            self.profile
                .sampler_end_of_packet
                .record(sampler_start.elapsed());
        }
        if timestamp_ns < self.start_ns || timestamp_ns >= self.end_ns {
            return;
        }
        if sampler_fired.iter().any(|fired| *fired) {
            self.append_row(timestamp_ns, sampler_fired, engine);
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
    }

    fn emit_clock_samples_before(&mut self, timestamp_ns: Timestamp, engine: &MarketDataEngine) {
        self.emit_clock_samples_until(timestamp_ns, false, engine);
    }

    fn emit_clock_samples_at(&mut self, timestamp_ns: Timestamp, engine: &MarketDataEngine) {
        self.emit_clock_samples_until(timestamp_ns, true, engine);
    }

    fn emit_remaining_clock_samples(&mut self, engine: &MarketDataEngine) {
        self.emit_clock_samples_until(self.end_ns, false, engine);
    }

    fn emit_clock_samples_until(
        &mut self,
        cutoff_ns: Timestamp,
        include_cutoff: bool,
        engine: &MarketDataEngine,
    ) {
        #[cfg(feature = "profiling")]
        let start = self.profile.enabled().then(Instant::now);
        loop {
            let Some(next_timestamp_ns) =
                self.next_clock_timestamp_before(cutoff_ns, include_cutoff)
            else {
                break;
            };

            let mut sampler_fired = vec![false; self.samplers.len()];
            for clock in &mut self.clock_samplers {
                if clock.next_timestamp_ns == next_timestamp_ns {
                    sampler_fired[clock.sampler_index] = true;
                    clock.next_timestamp_ns =
                        clock.next_timestamp_ns.saturating_add(clock.interval_ns);
                }
            }
            self.append_row(next_timestamp_ns, sampler_fired, engine);
        }
        #[cfg(feature = "profiling")]
        if let Some(start) = start {
            self.profile.clock_samples.record(start.elapsed());
        }
    }

    fn next_clock_timestamp_before(
        &self,
        cutoff_ns: Timestamp,
        include_cutoff: bool,
    ) -> Option<Timestamp> {
        self.clock_samplers
            .iter()
            .map(|clock| clock.next_timestamp_ns)
            .filter(|timestamp_ns| *timestamp_ns < self.end_ns)
            .filter(|timestamp_ns| {
                if include_cutoff {
                    *timestamp_ns <= cutoff_ns
                } else {
                    *timestamp_ns < cutoff_ns
                }
            })
            .min()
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
        #[cfg(feature = "profiling")]
        let start = self.profile.enabled().then(Instant::now);
        self.fulfill_matching_lookaheads(
            |instance| {
                instance.time_target().is_some_and(|target_ns| {
                    if include_cutoff {
                        target_ns <= cutoff_ns
                    } else {
                        target_ns < cutoff_ns
                    }
                })
            },
            engine,
        );
        #[cfg(feature = "profiling")]
        if let Some(start) = start {
            self.profile.time_lookaheads.record(start.elapsed());
        }
    }

    fn fulfill_market_update_lookaheads(
        &mut self,
        cycles: &[MarketDataEngineCycle],
        engine: &MarketDataEngine,
    ) {
        for cycle in cycles {
            let update_match = self.market_update_match(cycle);
            self.fulfill_matching_lookaheads(
                |instance| instance.on_market_update(cycle, update_match),
                engine,
            );
        }
    }

    fn fulfill_signal_lookaheads(&mut self, engine: &MarketDataEngine) {
        let dirty_signals = self.packet_dirty_signals.clone();
        self.fulfill_matching_lookaheads(
            |instance| {
                instance.clock_signal_changed(&dirty_signals) && instance.on_end_of_packet(engine)
            },
            engine,
        );
    }

    fn fulfill_matching_lookaheads(
        &mut self,
        mut should_fulfill: impl FnMut(&mut LookaheadInstance) -> bool,
        engine: &MarketDataEngine,
    ) {
        let mut remaining = Vec::with_capacity(self.lookahead_instances.len());
        for mut instance in std::mem::take(&mut self.lookahead_instances) {
            if should_fulfill(&mut instance) {
                self.fulfill_lookahead(instance, engine);
            } else {
                remaining.push(instance);
            }
        }
        self.lookahead_instances = remaining;
    }

    fn fulfill_lookahead(&mut self, instance: LookaheadInstance, engine: &MarketDataEngine) {
        let value = formatted_signal_snapshot(engine, &instance.signal);
        if let Some(row) = self.rows.get_mut(instance.row_index)
            && let Some(column) = row.lookahead_values.get_mut(instance.lookahead_index)
        {
            *column = Some(value);
        }
    }

    fn market_update_match(&mut self, cycle: &MarketDataEngineCycle) -> MarketUpdateMatch {
        match cycle {
            MarketDataEngineCycle::Trade { .. } => MarketUpdateMatch {
                trade: true,
                book: false,
                bbo: false,
            },
            MarketDataEngineCycle::Book { update, .. } => {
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
                let previous = self
                    .bbo_by_instrument
                    .insert(update.feed.instrument().clone(), bbo.clone());
                let bbo_changed = previous.as_ref().map(|last| last != &bbo).unwrap_or(true);
                MarketUpdateMatch {
                    trade: false,
                    book: !update.is_synthetic,
                    bbo: !update.is_synthetic && bbo_changed,
                }
            }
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
                self.lookahead_instances.push(instance);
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

fn first_clock_tick_after(start_ns: Timestamp, interval_ns: Timestamp) -> Timestamp {
    let remainder = start_ns % interval_ns;
    if remainder == 0 {
        start_ns.saturating_add(interval_ns)
    } else {
        start_ns.saturating_add(interval_ns - remainder)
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
mod tests {
    use super::*;
    use algo_mm_core::Side;
    use algo_mm_feed::{BookUpdate, FeedBookLevel, OrderBookUpdate, TradeUpdate};
    use algo_mm_strategy::{BookSnapshot, KuruTradeOrderUpdate, MarketDataUpdate};
    use std::collections::BTreeSet;

    #[test]
    fn trade_sampler_snapshots_signals_at_callback_time() {
        let json = r#"{
          "samplers": [
            {
              "id": "TradeSampler:any",
              "type": "TradeSampler",
              "instrument": "KURU.MONUSDC"
            }
          ],
          "signals": [
            {
              "id": "TradeAttrImpulse:signed",
              "type": "TradeAttrImpulse",
              "instrument": "KURU.MONUSDC",
              "attr": "signed_quantity"
            }
          ],
          "capture_signals": ["TradeAttrImpulse:signed"],
          "feeds": [{ "instrument": "KURU.MONUSDC" }],
          "start_ts": 0,
          "end_ts": 1000,
          "output_format": "csv"
        }"#;
        let config = DataCaptureConfig::from_json(json).unwrap();
        let mut market_data = MarketDataEngine::from_signal_configs(
            &config.signals,
            BTreeSet::from([InstrumentId::from("KURU.MONUSDC")]),
            &SignalRegistry::with_builtins(),
        )
        .unwrap();
        let mut data_capture = DataCaptureProcess::new(&config, 0, 1000).unwrap();

        apply_packet_to_capture(
            MarketDataPacket::new(vec![
                MarketDataUpdate::trade_update(
                    "KURU.MONUSDC",
                    TradeUpdate::new(100, Side::Buy, 1.0, 7.0),
                ),
                MarketDataUpdate::trade_update(
                    "KURU.MONUSDC",
                    TradeUpdate::new(100, Side::Sell, 1.0, 3.0),
                ),
            ]),
            &mut market_data,
            &mut data_capture,
        );

        assert_eq!(
            data_capture.to_csv(),
            "timestamp,TradeSampler:any,trade_signed_quantity\n100,1,7.000000\n100,1,-3.000000\n"
        );
    }

    #[test]
    fn impulse_sampler_coalesces_with_trade_sampler_rows() {
        let json = r#"{
          "samplers": [
            {
              "id": "TradeSampler:any",
              "type": "TradeSampler",
              "instrument": "KURU.MONUSDC"
            },
            {
              "id": "ImpulseSampler:signed",
              "type": "ImpulseSampler",
              "input_signal": "TradeAttrImpulse:signed"
            }
          ],
          "signals": [
            {
              "id": "TradeAttrImpulse:signed",
              "type": "TradeAttrImpulse",
              "instrument": "KURU.MONUSDC",
              "attr": "signed_quantity"
            }
          ],
          "capture_signals": ["TradeAttrImpulse:signed"],
          "feeds": [{ "instrument": "KURU.MONUSDC" }],
          "start_ts": 0,
          "end_ts": 1000,
          "output_format": "csv"
        }"#;
        let config = DataCaptureConfig::from_json(json).unwrap();
        let mut market_data = MarketDataEngine::from_signal_configs(
            &config.signals,
            BTreeSet::from([InstrumentId::from("KURU.MONUSDC")]),
            &SignalRegistry::with_builtins(),
        )
        .unwrap();
        let mut data_capture = DataCaptureProcess::new(&config, 0, 1000).unwrap();

        apply_packet_to_capture(
            MarketDataPacket::trade_update(
                "KURU.MONUSDC",
                TradeUpdate::new(100, Side::Buy, 1.0, 7.0),
            ),
            &mut market_data,
            &mut data_capture,
        );
        apply_packet_to_capture(
            MarketDataPacket::trade_update(
                "KURU.MONUSDC",
                TradeUpdate::new(101, Side::Buy, 1.5, 7.0),
            ),
            &mut market_data,
            &mut data_capture,
        );

        assert_eq!(
            data_capture.to_csv(),
            "timestamp,TradeSampler:any,ImpulseSampler:signed,trade_signed_quantity\n100,1,1,7.000000\n101,1,1,7.000000\n"
        );
    }

    #[test]
    fn trade_sampler_can_sample_once_at_end_of_packet() {
        let json = r#"{
          "samplers": [
            {
              "id": "TradeSampler:eop",
              "type": "TradeSampler",
              "instrument": "KURU.MONUSDC",
              "min_quantity": 10,
              "end_of_packet": true
            }
          ],
          "signals": [
            {
              "id": "TradePacketAccumulatorImpulse:signed",
              "type": "TradePacketAccumulatorImpulse",
              "instrument": "KURU.MONUSDC",
              "attr": "signed_quantity"
            }
          ],
          "capture_signals": ["TradePacketAccumulatorImpulse:signed"],
          "feeds": [{ "instrument": "KURU.MONUSDC" }],
          "start_ts": 0,
          "end_ts": 1000,
          "output_format": "csv"
        }"#;
        let config = DataCaptureConfig::from_json(json).unwrap();
        let mut market_data = MarketDataEngine::from_signal_configs(
            &config.signals,
            BTreeSet::from([InstrumentId::from("KURU.MONUSDC")]),
            &SignalRegistry::with_builtins(),
        )
        .unwrap();
        let mut data_capture = DataCaptureProcess::new(&config, 0, 1000).unwrap();

        apply_packet_to_capture(
            MarketDataPacket::new(vec![
                MarketDataUpdate::trade_update(
                    "KURU.MONUSDC",
                    TradeUpdate::new(100, Side::Buy, 1.0, 7.0),
                ),
                MarketDataUpdate::trade_update(
                    "KURU.MONUSDC",
                    TradeUpdate::new(100, Side::Sell, 1.0, 3.0),
                ),
            ]),
            &mut market_data,
            &mut data_capture,
        );
        data_capture.on_end_of_packet(100, &market_data);
        market_data.on_after_packet();

        apply_packet_to_capture(
            MarketDataPacket::new(vec![
                MarketDataUpdate::trade_update(
                    "KURU.MONUSDC",
                    TradeUpdate::new(101, Side::Buy, 1.0, 4.0),
                ),
                MarketDataUpdate::trade_update(
                    "KURU.MONUSDC",
                    TradeUpdate::new(101, Side::Sell, 1.0, 5.0),
                ),
            ]),
            &mut market_data,
            &mut data_capture,
        );
        data_capture.on_end_of_packet(101, &market_data);
        market_data.on_after_packet();

        assert_eq!(
            data_capture.to_csv(),
            "timestamp,TradeSampler:eop,trade_packet_signed_quantity\n100,1,4.000000\n"
        );
    }

    #[test]
    fn book_sampler_snapshots_signals_at_callback_time() {
        let json = r#"{
          "samplers": [
            {
              "id": "BookSampler:any",
              "type": "BookSampler",
              "instrument": "KURU.MONUSDC"
            }
          ],
          "signals": [
            {
              "id": "Midpoint:mid",
              "type": "Midpoint",
              "instrument": "KURU.MONUSDC"
            }
          ],
          "capture_signals": ["Midpoint:mid"],
          "feeds": [{ "instrument": "KURU.MONUSDC" }],
          "start_ts": 0,
          "end_ts": 1000,
          "output_format": "csv"
        }"#;
        let config = DataCaptureConfig::from_json(json).unwrap();
        let mut market_data = MarketDataEngine::from_signal_configs(
            &config.signals,
            BTreeSet::from([InstrumentId::from("KURU.MONUSDC")]),
            &SignalRegistry::with_builtins(),
        )
        .unwrap();
        let mut data_capture = DataCaptureProcess::new(&config, 0, 1000).unwrap();

        apply_packet_to_capture(
            MarketDataPacket::new(vec![
                MarketDataUpdate::book_snapshot(BookSnapshot::new(
                    100,
                    "KURU.MONUSDC",
                    vec![FeedBookLevel::aggregate(10.0, 1.0)],
                    vec![FeedBookLevel::aggregate(12.0, 1.0)],
                )),
                MarketDataUpdate::book_snapshot(BookSnapshot::new(
                    100,
                    "KURU.MONUSDC",
                    vec![FeedBookLevel::aggregate(20.0, 1.0)],
                    vec![FeedBookLevel::aggregate(22.0, 1.0)],
                )),
            ]),
            &mut market_data,
            &mut data_capture,
        );

        assert_eq!(
            data_capture.to_csv(),
            "timestamp,BookSampler:any,Midpoint:mid\n100,1,11.000000\n100,1,21.000000\n"
        );
    }

    #[test]
    fn trade_order_update_samples_once_after_all_emitted_cycles() {
        let json = r#"{
          "samplers": [
            {
              "id": "BookSampler:any",
              "type": "BookSampler",
              "instrument": "KURU.MONUSDC"
            },
            {
              "id": "TradeSampler:any",
              "type": "TradeSampler",
              "instrument": "KURU.MONUSDC"
            }
          ],
          "signals": [
            {
              "id": "BookField:bid_quantity",
              "type": "BookField",
              "instrument": "KURU.MONUSDC",
              "side": "bid",
              "field": "quantity",
              "level": 0
            },
            {
              "id": "TradeAttrImpulse:signed",
              "type": "TradeAttrImpulse",
              "instrument": "KURU.MONUSDC",
              "attr": "signed_quantity"
            }
          ],
          "capture_signals": ["BookField:bid_quantity", "TradeAttrImpulse:signed"],
          "feeds": [{ "instrument": "KURU.MONUSDC" }],
          "start_ts": 0,
          "end_ts": 1000,
          "output_format": "csv"
        }"#;
        let config = DataCaptureConfig::from_json(json).unwrap();
        let mut market_data = MarketDataEngine::from_signal_configs(
            &config.signals,
            BTreeSet::from([InstrumentId::from("KURU.MONUSDC")]),
            &SignalRegistry::with_builtins(),
        )
        .unwrap();
        let mut data_capture = DataCaptureProcess::new(&config, 0, 1000).unwrap();

        apply_packet_to_capture(
            MarketDataPacket::new(vec![MarketDataUpdate::kuru_trade_order(
                "KURU.MONUSDC",
                KuruTradeOrderUpdate {
                    order_book_update: OrderBookUpdate::new(
                        BookUpdate::new(100, Side::Buy, 10.0, 0.0, 2.0),
                        "order-1",
                        2.0,
                    ),
                    trade_update: TradeUpdate::new(100, Side::Buy, 10.0, 2.0),
                    order_id: 1,
                    maker: "maker".to_owned(),
                    taker: "taker".to_owned(),
                    maker_side: Side::Sell,
                    taker_side: Side::Buy,
                    price_raw: "10".to_owned(),
                    price: 10.0,
                    filled_size_raw: "2".to_owned(),
                    filled_size: 2.0,
                    remaining_size_raw: "0".to_owned(),
                    remaining_size: 0.0,
                    notional: 20.0,
                },
            )]),
            &mut market_data,
            &mut data_capture,
        );

        assert_eq!(
            data_capture.to_csv(),
            "timestamp,BookSampler:any,TradeSampler:any,best_bid_quantity_0,trade_signed_quantity\n100,1,1,2.000000,2.000000\n"
        );
    }

    #[test]
    fn eop_signal_sampler_samples_before_impulse_reset() {
        let (mut market_data, mut data_capture) =
            eop_capture("absolute", "EOPSignalSampler:absolute");

        apply_trade_packet(&mut market_data, &mut data_capture, 100, Side::Buy, 7.0);
        market_data.on_after_packet();

        assert_eq!(
            data_capture.to_csv(),
            "timestamp,EOPSignalSampler:absolute,trade_signed_quantity\n100,1,7.000000\n"
        );
    }

    #[test]
    fn eop_signal_sampler_relative_mode_uses_last_fired_value() {
        let (mut market_data, mut data_capture) =
            eop_capture("relative", "EOPSignalSampler:relative");

        apply_trade_packet(&mut market_data, &mut data_capture, 100, Side::Buy, 7.0);
        market_data.on_after_packet();
        apply_trade_packet(&mut market_data, &mut data_capture, 101, Side::Buy, 9.0);
        market_data.on_after_packet();
        apply_trade_packet(&mut market_data, &mut data_capture, 102, Side::Sell, 10.0);
        market_data.on_after_packet();

        assert_eq!(
            data_capture.to_csv(),
            "timestamp,EOPSignalSampler:relative,trade_signed_quantity\n100,1,7.000000\n102,1,-10.000000\n"
        );
    }

    #[test]
    fn clock_sampler_injects_rows_at_absolute_intervals() {
        let json = r#"{
          "samplers": [
            {
              "id": "ClockSampler:1s",
              "type": "ClockSampler",
              "interval_ms": 1000
            }
          ],
          "signals": [],
          "capture_signals": [],
          "feeds": [{ "instrument": "KURU.MONUSDC" }],
          "start_ts": 0,
          "end_ts": 3000000000,
          "output_format": "csv"
        }"#;
        let config = DataCaptureConfig::from_json(json).unwrap();
        let mut market_data = MarketDataEngine::from_signal_configs(
            &config.signals,
            BTreeSet::from([InstrumentId::from("KURU.MONUSDC")]),
            &SignalRegistry::with_builtins(),
        )
        .unwrap();
        let mut data_capture = DataCaptureProcess::new(&config, 0, 3_000_000_000).unwrap();

        apply_trade_packet_with_clock(&mut market_data, &mut data_capture, 100, Side::Buy, 1.0);
        apply_trade_packet_with_clock(&mut market_data, &mut data_capture, 500, Side::Buy, 1.0);
        apply_trade_packet_with_clock(
            &mut market_data,
            &mut data_capture,
            1_000_000_000,
            Side::Buy,
            1.0,
        );
        apply_trade_packet_with_clock(
            &mut market_data,
            &mut data_capture,
            1_500_000_000,
            Side::Buy,
            1.0,
        );
        apply_trade_packet_with_clock(
            &mut market_data,
            &mut data_capture,
            2_000_000_000,
            Side::Buy,
            1.0,
        );
        data_capture.emit_remaining_clock_samples(&market_data);

        assert_eq!(
            data_capture.to_csv(),
            "timestamp,ClockSampler:1s\n1000000000,1\n2000000000,1\n"
        );
    }

    #[test]
    fn clock_sampler_injects_rows_when_no_packets_arrive() {
        let json = r#"{
          "samplers": [
            {
              "id": "ClockSampler:1s",
              "type": "ClockSampler",
              "interval_ms": 1000
            }
          ],
          "signals": [],
          "capture_signals": [],
          "feeds": [{ "instrument": "KURU.MONUSDC" }],
          "start_ts": 500000000,
          "end_ts": 3000000000,
          "output_format": "csv"
        }"#;
        let config = DataCaptureConfig::from_json(json).unwrap();
        let market_data = MarketDataEngine::from_signal_configs(
            &config.signals,
            BTreeSet::from([InstrumentId::from("KURU.MONUSDC")]),
            &SignalRegistry::with_builtins(),
        )
        .unwrap();
        let mut data_capture =
            DataCaptureProcess::new(&config, 500_000_000, 3_000_000_000).unwrap();

        data_capture.emit_remaining_clock_samples(&market_data);

        assert_eq!(
            data_capture.to_csv(),
            "timestamp,ClockSampler:1s\n1000000000,1\n2000000000,1\n"
        );
    }

    fn eop_capture(mode: &str, sampler_id: &str) -> (MarketDataEngine, DataCaptureProcess) {
        let json = format!(
            r#"{{
              "samplers": [
                {{
                  "id": "{sampler_id}",
                  "type": "EOPSignalSampler",
                  "input_signal": "TradeAttrImpulse:signed",
                  "threshold": "Constant:threshold",
                  "mode": "{mode}"
                }}
              ],
              "signals": [
                {{
                  "id": "TradeAttrImpulse:signed",
                  "type": "TradeAttrImpulse",
                  "instrument": "KURU.MONUSDC",
                  "attr": "signed_quantity"
                }},
                {{
                  "id": "Constant:threshold",
                  "type": "Constant",
                  "value": 5.0
                }}
              ],
              "capture_signals": ["TradeAttrImpulse:signed"],
              "feeds": [{{ "instrument": "KURU.MONUSDC" }}],
              "start_ts": 0,
              "end_ts": 1000,
              "output_format": "csv"
            }}"#
        );
        let config = DataCaptureConfig::from_json(&json).unwrap();
        let market_data = MarketDataEngine::from_signal_configs(
            &config.signals,
            BTreeSet::from([InstrumentId::from("KURU.MONUSDC")]),
            &SignalRegistry::with_builtins(),
        )
        .unwrap();
        let data_capture = DataCaptureProcess::new(&config, 0, 1000).unwrap();
        (market_data, data_capture)
    }

    fn apply_trade_packet(
        market_data: &mut MarketDataEngine,
        data_capture: &mut DataCaptureProcess,
        timestamp_ns: Timestamp,
        side: Side,
        size: f64,
    ) {
        let packet = MarketDataPacket::trade_update(
            "KURU.MONUSDC",
            TradeUpdate::new(timestamp_ns, side, 1.0, size),
        );
        apply_packet_to_capture(packet, market_data, data_capture);
        market_data.on_before_end_of_packet();
        data_capture.on_end_of_packet(timestamp_ns, market_data);
    }

    fn apply_trade_packet_with_clock(
        market_data: &mut MarketDataEngine,
        data_capture: &mut DataCaptureProcess,
        timestamp_ns: Timestamp,
        side: Side,
        size: f64,
    ) {
        data_capture.emit_clock_samples_before(timestamp_ns, market_data);
        apply_trade_packet(market_data, data_capture, timestamp_ns, side, size);
        market_data.on_after_packet();
        data_capture.emit_clock_samples_at(timestamp_ns, market_data);
    }
}
