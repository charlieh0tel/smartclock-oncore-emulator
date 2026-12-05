//! `cns`: the CNS Clock II's GPS receiver, a Synergy SSR-M8F+ speaking
//! Motorola M12+ binary at 9600 8N1, on the host it is plugged into.
//!
//! Its settings and, if it is to be held anywhere, its position come from
//! a private config kept outside every repository.  Every command that
//! changes the receiver is shown and sent only with `--yes`, and logged.
//! No position is ever printed or logged; only distances between two.

mod commands;
mod config;
mod events;
mod geo;
mod m12;
mod receiver;
mod wire;

use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

use anyhow::{Context, Result};
use clap::{Args, Parser, Subcommand};

use crate::config::Config;
use crate::events::Events;
use crate::geo::Geodetic;
use crate::receiver::Receiver;

const BAUD: u32 = 9600;
/// How long one read of the port waits for bytes.
const PORT_READ_TIMEOUT: Duration = Duration::from_millis(200);

#[derive(Debug, Parser)]
#[command(version, about = "The CNS Clock II's GPS receiver: check, set and hold it")]
struct Cli {
    /// The private config (default: `$XDG_CONFIG_HOME/bench/cns.toml`, else
    /// `~/.config/bench/cns.toml`).
    #[arg(long, global = true)]
    config: Option<PathBuf>,
    /// The receiver's serial port, in place of the config's.
    #[arg(long, global = true)]
    device: Option<PathBuf>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Every setting against the config, the hold and the configured position.
    Check,
    /// Show the settings that differ from the config; with --yes, set and save them.
    Set(Send),
    /// The receiver's settings as the config's `[settings]` table.
    Dump,
    /// Save every setting to the receiver's nonvolatile memory (`@@Sm`).
    Save(Send),
    /// The hold position.
    #[command(subcommand)]
    Position(PositionCommand),
    /// Start an auto-survey (`@@Gd` 3), which ends in position hold.
    Survey {
        #[command(flatten)]
        send: Send,
        /// Follow it to the hold, then save.
        #[arg(long)]
        wait: bool,
    },
    /// Fix, satellites, antenna, Time RAIM, clock and time, once.
    Status,
    /// A line a second; flags the hold lost, a Time RAIM alarm, an antenna fault.
    Watch {
        /// Stop after this many seconds.
        #[arg(long)]
        count: Option<u64>,
    },
    /// The receiver's identity (`@@Cj`).
    Id,
}

#[derive(Debug, Subcommand)]
enum PositionCommand {
    /// Distances between `@@As`, the held position and the configured one.
    Show,
    /// Hold at a position from the command line or the config.
    Set {
        #[command(flatten)]
        source: PositionSource,
        #[command(flatten)]
        send: Send,
    },
}

#[derive(Debug, Args)]
#[group(required = true, multiple = true)]
struct PositionSource {
    /// Degrees north.
    #[arg(long, requires_all = ["longitude", "height"], conflicts_with = "from_config", allow_negative_numbers = true)]
    latitude: Option<f64>,
    /// Degrees east.
    #[arg(long, requires_all = ["latitude", "height"], allow_negative_numbers = true)]
    longitude: Option<f64>,
    /// Meters above the WGS 84 ellipsoid.
    #[arg(long, requires_all = ["latitude", "longitude"], allow_negative_numbers = true)]
    height: Option<f64>,
    /// The config's `[position]`.
    #[arg(long)]
    from_config: bool,
}

#[derive(Debug, Args)]
struct Send {
    /// Send; without it, only show what would be sent.
    #[arg(long)]
    yes: bool,
}

fn main() -> ExitCode {
    match run(Cli::parse()) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(error) => {
            eprintln!("cns: {error:#}");
            ExitCode::from(2)
        }
    }
}

/// The config, required for `check`, `set` and `position set --from-config`;
/// otherwise read if there.
fn load_config(cli: &Cli, required: bool) -> Result<Option<Config>> {
    let path = match &cli.config {
        Some(path) => path.clone(),
        None => config::default_path()?,
    };
    if required || cli.config.is_some() || path.exists() { config::load(&path).map(Some) } else { Ok(None) }
}

fn run(cli: Cli) -> Result<bool> {
    let required = matches!(
        &cli.command,
        Command::Check
            | Command::Set(_)
            | Command::Position(PositionCommand::Set {
                source: PositionSource { from_config: true, .. },
                ..
            })
    );
    let config = load_config(&cli, required)?;
    let device = cli
        .device
        .clone()
        .or_else(|| config.as_ref().map(|c| c.device.clone()))
        .context("no device: give --device or a config")?;
    let events = config.as_ref().and_then(|c| c.events.clone()).map_or_else(Events::none, Events::to_file);
    let port = serialport::new(device.to_string_lossy(), BAUD)
        .timeout(PORT_READ_TIMEOUT)
        .open()
        .with_context(|| format!("opening {}", device.display()))?;
    let mut receiver = Receiver::new(port, events);
    let configured = commands::configured_position(config.as_ref())?;
    let wanted =
        || -> Result<config::Wanted> { config.as_ref().context("this needs the config")?.settings.wanted() };
    match cli.command {
        Command::Check => commands::check(&mut receiver, &wanted()?, configured),
        Command::Set(send) => commands::set(&mut receiver, &wanted()?, send.yes),
        Command::Dump => {
            print!("{}", commands::dump(&mut receiver)?);
            Ok(true)
        }
        Command::Save(send) => {
            if send.yes {
                commands::save(&mut receiver)
            } else {
                println!("would send @@Sm 1; --yes sends it");
                Ok(true)
            }
        }
        Command::Position(PositionCommand::Show) => {
            commands::position_show(&mut receiver, configured).map(|()| true)
        }
        Command::Position(PositionCommand::Set { source, send }) => {
            let position = match source {
                PositionSource { from_config: true, .. } => {
                    configured.context("the config has no [position]")?
                }
                PositionSource {
                    latitude: Some(latitude_deg),
                    longitude: Some(longitude_deg),
                    height: Some(ellipsoid_height_m),
                    ..
                } => Geodetic { latitude_deg, longitude_deg, ellipsoid_height_m }.to_position()?,
                PositionSource { .. } => {
                    anyhow::bail!("give --latitude, --longitude and --height, or --from-config")
                }
            };
            commands::position_set(&mut receiver, position, send.yes)
        }
        Command::Survey { send, wait } => commands::survey(&mut receiver, send.yes, wait),
        Command::Status => commands::status(&mut receiver),
        Command::Watch { count } => commands::watch(&mut receiver, count),
        Command::Id => {
            println!("{}", receiver.identity()?);
            Ok(true)
        }
    }
}
