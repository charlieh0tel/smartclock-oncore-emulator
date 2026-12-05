# `cns`

The CNS Clock II's GPS receiver, a Synergy SSR-M8F+ (its `@@Cj`)
speaking Motorola M12+ binary at 9600 8N1, on the host it is plugged
into.  Messages per the M12+ User's Guide rev 6.X
(`third_party/motorola/m12plus-users-guide.pdf`), `@@Sm` per the CNS
Clock II manual (2024, p. 76, `third_party/cns/`); framing and units
from smartclock-gps.

Build with `cargo build --release`; run the binary on that host.

## Config

A private file outside every repository, default
`$XDG_CONFIG_HOME/bench/cns.toml`, else `~/.config/bench/cns.toml`
(`--config` for another).  `dump` writes its `[settings]` table.

```toml
device = "/dev/tty_cnsclockii"
events = "/home/USER/.local/state/bench/cns-events.log"

[settings]
pulse_offset_ns = 999999000     # @@Ay
cable_delay_ns = 48             # @@Az
time_mode = "utc"               # @@Aw: gps, utc
mask_angle_deg = 5              # @@Ag
atmospheric_correction = "both" # @@Aq: none, ionospheric, tropospheric, both
pulse_control = "continuous"    # @@Gc: off, continuous, tracking, traim
traim = "on"                    # @@Ge: off, on
traim_alarm_limit_ns = 500      # @@Gf, a multiple of 100

[position]                      # optional; left out, the position is left alone
latitude_deg = 0.0
longitude_deg = 0.0
ellipsoid_height_m = 0.0
```

`--device` stands in for the config's port; commands that need no
settings run without a config.

## Commands

| Command | Does |
| ------- | ---- |
| `check` | each setting against the config, `@@Ha`'s hold, and `@@As` against `[position]` if given; exit 1 on a difference |
| `set [--yes]` | the commands for each setting that differs; `--yes` sends them, checks each answer and saves (`@@Sm` 1) |
| `dump` | the receiver's settings as `[settings]` |
| `save [--yes]` | `@@Sm` 1 |
| `position show` | distances between `@@As`, the held position and `[position]` |
| `position set (--latitude D --longitude D --height M \| --from-config) [--yes]` | `@@Gd` 0, `@@As`, `@@Gd` 1, waits for the hold, saves |
| `survey [--yes] [--wait]` | `@@Gd` 3, auto-survey (10,000 fixes, about 2.8 h) ending in hold; `--wait` follows it and saves |
| `status` | fix, satellites, antenna, Time RAIM, clock and time from one `@@Ha` and `@@Hn` |
| `watch [--count N]` | a line a second; flags the hold lost or regained, a Time RAIM alarm, an antenna fault |
| `id` | `@@Cj` |

Exit status: 0 as wanted, 1 a difference or fault, 2 an error.

Nothing that changes the receiver is sent without `--yes`; each command
sent is appended to `events` with its UTC time.  No position is printed
or logged: only distances between two.  Height is above the WGS 84
ellipsoid (`@@As` type 0).

## The receiver

- `@@Gd` reads 0 even while it holds: the hold is read from `@@Ha`'s
  receiver status (mode 100 and position lock).
- Its settings survive a power cycle; position hold does only once
  saved with `@@Sm` 1.
- It holds about 0.25 m from its `@@As`.
- `@@Ha`'s oscillator offset and temperature are outside the manual's
  ranges: not filled as the manual says; `status` marks them.
- `@@Gc`'s query is 40 40 47 63 FF DB 0D 0A; the manual's complete
  string leaves out the 0xFF.
- It streams `@@Ha`, `@@Hn`, `@@Wo` (CNS's own) and `@@Bb`; the tool
  skips those it does not read.

The M12+ codecs here move to smartclock-gps-m12, a crate beside
smartclock-gps, once it is released.
