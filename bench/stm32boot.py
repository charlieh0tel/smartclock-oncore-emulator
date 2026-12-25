"""Flashes an STM32 through its ROM serial bootloader (ST AN3155, USART protocol), for parts
`stm32flash` does not know, such as the STM32C091 (ID 0x44d): connect, ID, mass erase, write,
read back, and with `--go` start the firmware (the emulator's then resets itself, out of the
bootloader's state).  A blank STM32C0's first flash needs a power cycle instead, to clear its
EMPTY flag (AN5673).  `build` prints the build identity the flash holds (`oncore-fw/build.rs`),
as `firmware/tools/board_serial.py` does over SWD.

    uv run python stm32boot.py id [--knock] DEVICE
    uv run python stm32boot.py write [--knock] [--go] [--model MODEL] DEVICE FIRMWARE.bin
    uv run python stm32boot.py model [--knock] [--go] [--model MODEL] DEVICE
    uv run python stm32boot.py build [--knock] [--go] DEVICE
    uv run python stm32boot.py {id,build} --relay [--resume SETTING] DEVICE
    uv run python stm32boot.py model --relay [--resume SETTING] [--model MODEL] DEVICE
    uv run python stm32boot.py write --relay [--resume SETTING] [--model MODEL] DEVICE FIRMWARE.bin

DEVICE is a local port or a pyserial URL, such as `rfc2217://HOST:PORT` for one behind ser2net.

The board's bootloader must be running: a blank part starts it itself; `--knock` has the
emulator's firmware start it, with the bench knock, `@@Zb`, on the instrument's port (J1 through
the jig, or J5) at 9600 8N1, answered with the same frame before the board jumps.

`--relay` reaches a board in a SmartClock through the instrument's console relay
(`smartclock-cli passthrough --baud 9600 --framing 8N1 --then-baud 19200 --then-framing 8E1`,
started first), DEVICE the instrument's port: zeros, the knock and its echo at 9600 8N1, a break
that switches the relay to 19200 8E1, the bootloader at that rate, Go, and a last break that resets
the instrument.

`--resume` goes back, with no knock, to a board a broken-off `--relay` run left in its bootloader,
its power on since.  It names the relay's setting now: `switched`, as the broken-off run left it
once it had printed `relay switched`, or `unswitched`, the relay started anew or never switched.
A break to a switched relay resets the instrument, so only `unswitched` sends one first.

The model is the Oncore the board presents: `vp`, `z3817a`, `ut-plus` or `vp-six`, a record in
flash's last page the firmware reads at power-up (`oncore-core/src/personality.rs`).  `model`
prints it, or sets it with `--model`, the firmware left alone; `write` keeps it, or sets it with
`--model`.  With none set the board is the VP.
"""

import argparse
import sys
import time
from enum import StrEnum
from pathlib import Path
from typing import Protocol

import serial

import oncore

BAUD = 57600
"""8E1; the bootloader takes its rate from the first 0x7F (AN3155, 2)."""
SYNC = 0x7F
ACK = 0x79
NACK = 0x1F
GET_ID = 0x02
GO = 0x21
READ_MEMORY = 0x11
WRITE_MEMORY = 0x31
EXTENDED_ERASE = 0x44
MASS_ERASE = b"\xff\xff"
"""Extended erase's special code for all of flash (AN3155, 3.8)."""
FLASH = 0x0800_0000
FLASH_BYTES = 256 * 1024
"""The STM32C091's."""
BUILD_TAG = b"ONCORE-BUILD "
BUILD_ID_LEN = 96
"""The build identity's room in flash, NUL-padded (`oncore-fw/src/main.rs`)."""
EVERY_MODEL = "models"
"""What starts the features in the build identity of firmware that takes its model from flash."""
PAGE_BYTES = 2048
"""What one page erase erases."""
MODEL_PAGE = FLASH_BYTES // PAGE_BYTES - 1
"""The model record's page, flash's last."""
MODEL_ADDRESS = FLASH + MODEL_PAGE * PAGE_BYTES
MODEL_TAG = b"ONCORE-MODEL"
MODEL_RECORD_LEN = 16
CHUNK = 256
"""The most one read or write moves (AN3155, 3.4 and 3.5)."""
ABANDON = bytes([SYNC]) * (1 + CHUNK + 1)
"""Ends whatever command a broken-off run left the bootloader in: the longest wait is a whole
write's count, data and checksum.  Any bytes over are bad commands, each answered NACK."""
WORD = 4
"""Writes are whole words; the last is padded with erased bytes."""
ERASED = 0xFF
READ_TIMEOUT_S = 1.0
ERASE_TIMEOUT_S = 30.0
ONCORE_BAUD = 9600
"""The instrument's port before the knock, 8N1 (VP reference p. 2)."""
ECHO_WAIT_S = 2.0
"""How long the knock's echo may take: a command is answered within the second."""
ECHO_READ_TIMEOUT_S = 0.1
RELAY_BAUD = 19200
"""The bootloader's rate through the relay, 8E1: the relay's second setting."""
RELAY_BREAK_S = 0.05
"""A break: the first switches the relay to its second setting, the next resets the instrument.
Long enough that a network's jitter between its start and end leaves a break; a longer one is
harmless to the relay."""
RELAY_SETTLE_S = 0.25
"""After the switch, time for the byte the relay sends on switching (`E`, often garbled, as the
port is still at 9600 8N1 when it comes) to arrive through a USB adapter's latency timer or a
network, to be discarded before the sync."""
LONGEST_COMMAND = 22
"""The board's longest instrument command, `@@` through LF (smartclock-gps `MAX_COMMAND`)."""
RELAY_FILLER = bytes(LONGEST_COMMAND)
"""Zeros before the knock through the relay: a command the instrument had begun when the relay
froze it ends in them (a bad checksum), and the board's deframer is idle for the knock."""


class Port(Protocol):
    """What the bootloader needs of a serial port."""

    timeout: float | None

    def write(self, data: bytes, /) -> object: ...
    def read(self, size: int, /) -> bytes: ...
    def reset_input_buffer(self) -> None: ...
    def flush(self) -> None: ...


class RelayPort(Port, Protocol):
    """What the relay needs besides: the break condition, and the rate and parity changed while
    open."""

    baudrate: int
    parity: str
    break_condition: bool


class RelaySetting(StrEnum):
    """Which of its two line settings the relay is on, for `--resume`."""

    UNSWITCHED = "unswitched"
    """The first, 9600 8N1: a break switches it."""
    SWITCHED = "switched"
    """The second, 19200 8E1: a break resets the instrument."""


class Model(StrEnum):
    """The Oncore a board presents; its place here is its code in the record
    (`oncore-core/src/personality.rs`, `Personality`)."""

    VP = "vp"
    """Six channels, and eight from the first `@@Ea`."""
    Z3817A = "z3817a"
    """The eight-channel VP as a 58503A leaves it, taking no commands."""
    UT_PLUS = "ut-plus"
    VP_SIX = "vp-six"
    """The six-channel VP alone."""


def model_record(model: Model) -> bytes:
    """`model`'s record: the tag, its code and the code's complement, and erased bytes."""
    code = list(Model).index(model)
    return (MODEL_TAG + bytes([code, code ^ 0xFF])).ljust(MODEL_RECORD_LEN, bytes([ERASED]))


def takes_model(identity: str) -> bool:
    """Whether the firmware with this build identity takes its model from flash."""
    fields = identity.split()
    return len(fields) > 2 and fields[2].split(",")[0] == EVERY_MODEL


def identity_in(data: bytes) -> str | None:
    """The build identity in `data`, to its NUL; None if it has none."""
    at = data.find(BUILD_TAG)
    if at < 0:
        return None
    return data[at : at + BUILD_ID_LEN].split(b"\0", 1)[0].decode("ascii", errors="replace")


class BootloaderError(Exception):
    """The bootloader refused or did not answer."""


class RefusalError(Exception):
    """What was asked does not suit the board or the image; the flash is as it was."""


def knocked(port: Port, wait_s: float = ECHO_WAIT_S, lead: bytes = b"") -> bool:
    """Sends `lead` and the knock on `port` and whether the knock's echo came back within
    `wait_s`."""
    port.reset_input_buffer()
    port.write(lead + oncore.BOOTLOADER_KNOCK)
    port.flush()
    heard = b""
    deadline = time.monotonic() + wait_s
    while time.monotonic() < deadline:
        heard += port.read(len(oncore.BOOTLOADER_KNOCK))
        if oncore.BOOTLOADER_KNOCK in heard:
            return True
    return False


def xor(data: bytes) -> int:
    """The XOR of `data`, AN3155's checksum."""
    total = 0
    for b in data:
        total ^= b
    return total


def address_frame(address: int) -> bytes:
    """An address, big-endian, and its checksum."""
    a = address.to_bytes(4, "big")
    return a + bytes([xor(a)])


def write_frame(data: bytes) -> bytes:
    """Write memory's count less one, the data, and their checksum."""
    body = bytes([len(data) - 1]) + data
    return body + bytes([xor(body)])


def padded(data: bytes) -> bytes:
    """`data` to a whole number of words, with erased bytes."""
    return data + bytes([ERASED]) * (-len(data) % WORD)


class Bootloader:
    """The ROM bootloader on `port`."""

    def __init__(self, port: Port) -> None:
        self._port = port

    def _ack(self, what: str) -> None:
        reply = self._port.read(1)
        if reply != bytes([ACK]):
            raise BootloaderError(f"{what}: {'NACK' if reply == bytes([NACK]) else 'no answer'}")

    def _send(self, data: bytes, what: str) -> None:
        self._port.write(data)
        self._ack(what)

    def _command(self, code: int, what: str) -> None:
        self._send(bytes([code, code ^ 0xFF]), what)

    def connect(self) -> None:
        """Syncs the bootloader's baud rate, first as it is, then after ending a command a
        broken-off run may have left it in ([`ABANDON`]).  Such a command is at worst a write
        of the run's own chunk, which `flash` erases again."""
        if self._synced():
            return
        self._port.write(ABANDON)
        while self._port.read(len(ABANDON)):
            pass
        if not self._synced():
            raise BootloaderError("no answer to 0x7F: is the bootloader running?")

    def _synced(self) -> bool:
        """Whether the bootloader answers 0x7F.  One already synced takes it as a command's
        first byte and waits; a second makes a bad command, which it answers NACK.  A stray
        byte before the answer (one late through a USB adapter) is passed over, not taken
        for no answer, which would send a second 0x7F to a bootloader that took the first."""
        self._port.reset_input_buffer()
        for _ in range(2):
            self._port.write(bytes([SYNC]))
            while reply := self._port.read(1):
                if reply in (bytes([ACK]), bytes([NACK])):
                    return True
        return False

    def product_id(self) -> int:
        self._command(GET_ID, "get ID")
        count = self._port.read(1)
        if not count:
            raise BootloaderError("get ID: no answer")
        pid = self._port.read(count[0] + 1)
        self._ack("get ID")
        return int.from_bytes(pid, "big")

    def _erase(self, which: bytes, what: str) -> None:
        self._command(EXTENDED_ERASE, "erase")
        timeout, self._port.timeout = self._port.timeout, ERASE_TIMEOUT_S
        try:
            self._send(which + bytes([xor(which)]), what)
        finally:
            self._port.timeout = timeout

    def mass_erase(self) -> None:
        self._erase(MASS_ERASE, "mass erase")

    def page_erase(self, page: int) -> None:
        """Erases one page: the count of pages less one, then its number (AN3155, 3.8)."""
        self._erase(bytes(2) + page.to_bytes(2, "big"), f"erase page {page}")

    def write(self, address: int, data: bytes) -> None:
        """`data`, at most [`CHUNK`] bytes, at `address`."""
        self._command(WRITE_MEMORY, "write")
        self._send(address_frame(address), f"write at {address:#010x}")
        self._send(write_frame(padded(data)), f"write at {address:#010x}")

    def read(self, address: int, count: int) -> bytes:
        """`count` bytes, at most [`CHUNK`], from `address`."""
        self._command(READ_MEMORY, "read")
        self._send(address_frame(address), f"read at {address:#010x}")
        self._send(bytes([count - 1, (count - 1) ^ 0xFF]), f"read at {address:#010x}")
        data = self._port.read(count)
        if len(data) != count:
            raise BootloaderError(f"read at {address:#010x}: {len(data)} of {count} bytes")
        return data

    def has_firmware(self) -> bool:
        """Whether flash starts with a vector table, which `flash` writes last."""
        return self.read(FLASH, WORD) != bytes([ERASED]) * WORD

    def go(self, address: int) -> None:
        """Starts the code whose vector table is at `address`."""
        self._command(GO, "go")
        self._send(address_frame(address), f"go to {address:#010x}")

    def build_identity(self) -> str | None:
        """The build identity in flash, to its NUL, reading from flash's start until it is
        whole; None if flash has none."""
        held = b""
        for offset in range(0, FLASH_BYTES, CHUNK):
            searched = max(0, len(held) - len(BUILD_TAG) + 1)
            held += self.read(FLASH + offset, CHUNK)
            at = held.find(BUILD_TAG, searched)
            if at >= 0:
                return self._identity_from(held[at:], FLASH + offset + CHUNK)
        return None

    def model(self) -> Model | None:
        """The model the record in flash names; None if there is none, or not a whole one."""
        record = self.read(MODEL_ADDRESS, MODEL_RECORD_LEN)
        return next((model for model in Model if model_record(model) == record), None)

    def set_model(self, model: Model) -> None:
        """Writes `model`'s record over the one in flash, if any."""
        self.page_erase(MODEL_PAGE)
        self._write_model(model)

    def _write_model(self, model: Model) -> None:
        """Writes `model`'s record to its page, erased already, and reads it back."""
        self.write(MODEL_ADDRESS, model_record(model))
        if self.model() is not model:
            raise BootloaderError(f"verify: differs at {MODEL_ADDRESS:#010x}")

    def _identity_from(self, held: bytes, next_address: int) -> str:
        """The identity starting `held`, reading on from `next_address` until it is whole."""
        while len(held) < BUILD_ID_LEN and next_address < FLASH + FLASH_BYTES:
            held += self.read(next_address, CHUNK)
            next_address += CHUNK
        identity = held[:BUILD_ID_LEN].split(b"\0", 1)[0]
        return identity.decode("ascii", errors="replace")

    def flash(self, image: bytes, model: Model | None = None) -> None:
        """Erases flash, then writes `model`'s record, if one is given, and `image`, and reads
        them back, the image's first chunk (the vector table) last: until then flash reads empty
        at power-on, and the part starts its ROM bootloader, not a part-written image."""
        self.mass_erase()
        if model is not None:
            self._write_model(model)
        chunks = range(0, len(image), CHUNK)
        for part in (chunks[1:], chunks[:1]):
            for offset in part:
                self.write(FLASH + offset, image[offset : offset + CHUNK])
            for offset in part:
                want = image[offset : offset + CHUNK]
                if self.read(FLASH + offset, len(want)) != want:
                    raise BootloaderError(f"verify: differs at {FLASH + offset:#010x}")


def relay_break(port: RelayPort) -> None:
    """A break of [`RELAY_BREAK_S`], timed here: pyserial's `send_break` on Linux is
    `tcsendbreak(fd, int(duration / 0.25))`, 0.25 to 0.5 s for anything under 0.25 s."""
    port.break_condition = True
    time.sleep(RELAY_BREAK_S)
    port.break_condition = False


def relay_bootloader(
    port: RelayPort, resume: RelaySetting | None = None, wait_s: float = ECHO_WAIT_S
) -> Bootloader:
    """The board's bootloader through the relay on `port`, open at 9600 8N1: the knock and its
    echo, unless `resume` says the board is in its bootloader already; the break that switches
    the relay, unless it is switched; and `port` to 19200 8E1."""
    if resume is None:
        if not knocked(port, wait_s, lead=RELAY_FILLER):
            raise BootloaderError("no answer to the knock")
        print("knock answered", flush=True)
    if resume is not RelaySetting.SWITCHED:
        relay_break(port)
        print("relay switched", flush=True)
    port.baudrate = RELAY_BAUD
    port.parity = serial.PARITY_EVEN
    time.sleep(RELAY_SETTLE_S)
    return Bootloader(port)


def open_port(
    device: str, baud: int, parity: str = serial.PARITY_NONE, timeout: float = READ_TIMEOUT_S
) -> serial.Serial:
    """`device`, a local port or a pyserial URL, eight bits and one stop bit."""
    return serial.serial_for_url(device, baudrate=baud, parity=parity, timeout=timeout)


def described(model: Model | None) -> str:
    """The model setting, as printed."""
    return "none set" if model is None else str(model)


def write_image(boot: Bootloader, image: bytes, model: Model | None) -> None:
    """Writes `image` with `model`'s record, or, none given, the one flash has."""
    if len(image) > MODEL_ADDRESS - FLASH:
        raise RefusalError(f"the image, {len(image)} bytes, runs into the model's page")
    aware = takes_model(identity_in(image) or "")
    if model is not None and not aware:
        raise RefusalError("the image takes no model from flash: leave out --model")
    held = boot.model()
    print(f"its model: {described(held)}", flush=True)
    kept = (model or held) if aware else None
    boot.flash(image, kept)
    print(f"wrote and verified {len(image)} bytes at {FLASH:#010x}")
    if held is not None and not aware:
        print("the image takes no model from flash: the setting is gone")
    elif kept is not None:
        print(f"its model now: {kept}")


def change_model(boot: Bootloader, model: Model) -> None:
    """Sets the model of a board whose firmware takes it."""
    if not takes_model(boot.build_identity() or ""):
        raise RefusalError("its firmware takes no model from flash: write one that does")
    boot.set_model(model)
    print(f"its model now: {model}")


def act(boot: Bootloader, action: str, image: Path | None, model: Model | None) -> bool:
    """`action` on the synced bootloader `boot`; whether it found what it looked for."""
    if action == "write" and image is not None:
        write_image(boot, image.read_bytes(), model)
    elif action == "model" and model is not None:
        change_model(boot, model)
    elif action == "model":
        print(f"its model: {described(boot.model())}")
    elif action == "build":
        identity = boot.build_identity()
        print(f"its build: {identity or 'none in flash'}")
        return identity is not None
    return True


def run(
    boot: Bootloader, action: str, image: Path | None, go: bool, model: Model | None = None
) -> bool:
    """`action` on the bootloader `boot`, then Go if `go`, a refused action's too: its flash is
    as it was.  Whether the action was done and found what it looked for."""
    boot.connect()
    print(f"product ID {boot.product_id():#05x}")
    try:
        done = act(boot, action, image, model)
    except RefusalError as e:
        print(f"refused: {e}", file=sys.stderr, flush=True)
        done = False
    if go:
        if not boot.has_firmware():
            raise BootloaderError("flash holds no firmware to start: write it")
        boot.go(FLASH)
        print("started", flush=True)
    elif action != "id":
        print("power-cycle the board to start it")
    return done


RELAY_LEFT = (
    "the instrument stays frozen; keep its power on.  If 'started' was printed, only its reset is"
    " left; if 'relay switched' was, go back with --resume switched; if neither, rerun as before,"
    " or with --resume unswitched if the knock was answered"
)
"""What to do after a `--relay` run breaks off, by the last thing it printed."""


def through_relay(args: argparse.Namespace) -> bool:
    """The action through a SmartClock's relay, the instrument reset after; whether it found
    what it looked for."""
    with open_port(args.device, ONCORE_BAUD, timeout=ECHO_READ_TIMEOUT_S) as port:
        boot = relay_bootloader(port, args.resume)
        port.timeout = READ_TIMEOUT_S
        found = run(
            boot,
            args.action,
            getattr(args, "image", None),
            go=True,
            model=getattr(args, "model", None),
        )
        relay_break(port)
    print("instrument reset")
    return found


def direct(args: argparse.Namespace) -> bool:
    """The action on a board whose port DEVICE is; whether it found what it looked for."""
    if args.knock:
        with open_port(args.device, ONCORE_BAUD, timeout=ECHO_READ_TIMEOUT_S) as port:
            if not knocked(port):
                raise BootloaderError("no answer to the knock")
        print("knock answered")
    with open_port(args.device, BAUD, parity=serial.PARITY_EVEN) as port:
        return run(
            Bootloader(port),
            args.action,
            getattr(args, "image", None),
            go=getattr(args, "go", False),
            model=getattr(args, "model", None),
        )


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    common = argparse.ArgumentParser(add_help=False)
    common.add_argument(
        "--knock", action="store_true", help="start the emulator's bootloader with @@Zb first"
    )
    common.add_argument(
        "--relay",
        action="store_true",
        help="through a SmartClock's console relay: knock, switch, bootloader, Go, reset",
    )
    common.add_argument(
        "--resume",
        type=RelaySetting,
        choices=list(RelaySetting),
        help="with --relay: the board left in its bootloader, the relay on this setting",
    )
    common.add_argument("device", help="a local port or a pyserial URL (rfc2217://HOST:PORT)")
    sub = parser.add_subparsers(dest="action", required=True)
    sub.add_parser("id", parents=[common])
    go = argparse.ArgumentParser(add_help=False)
    go.add_argument("--go", action="store_true", help="start the firmware after")
    model = argparse.ArgumentParser(add_help=False)
    model.add_argument(
        "--model", type=Model, choices=list(Model), help="set the Oncore the board presents"
    )
    write = sub.add_parser("write", parents=[common, go, model])
    write.add_argument("image", type=Path)
    sub.add_parser("build", parents=[common, go])
    sub.add_parser("model", parents=[common, go, model])
    args = parser.parse_args()
    if args.resume and not args.relay:
        parser.error("--resume is for --relay")
    try:
        found = through_relay(args) if args.relay else direct(args)
    except (BootloaderError, serial.SerialException) as e:
        frozen = f"; {RELAY_LEFT}" if args.relay else ""
        print(f"{args.device}: {e}{frozen}", file=sys.stderr)
        return 1
    return 0 if found else 1


if __name__ == "__main__":
    sys.exit(main())
