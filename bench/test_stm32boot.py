"""Tests for the ROM bootloader's protocol against a fake bootloader."""

from pathlib import Path

import pytest
import serial

import oncore
import stm32boot
from stm32boot import ACK, FLASH, NACK, Bootloader, BootloaderError, Model

PRODUCT_ID = 0x44D
"""The STM32C091/92's."""
IMAGE_BYTES = 600
"""An image over two chunks, not a whole number of words."""
GARBLED_SWITCH = b"\xfc"
"""The relay's E as the Z3801A's run heard it, sent before the port had switched."""
ECHO_GIVE_UP_S = 0.05
"""A short wait for an echo that will not come."""
IMAGE_PATTERN = 251
"""A prime, so no chunk of the image repeats another."""
IMAGE = bytes(i % IMAGE_PATTERN for i in range(IMAGE_BYTES))
BODY_WRITES = [FLASH + offset for offset in range(stm32boot.CHUNK, IMAGE_BYTES, stm32boot.CHUNK)]
"""The image's writes before its vector table's."""


ONE_PAGE = bytes(2)
"""Extended erase's count of pages less one, for one."""


class FakeBootloader:
    """Flash as a dict, answering AN3155's commands as a port."""

    def __init__(self) -> None:
        self.timeout: float | None = stm32boot.READ_TIMEOUT_S
        self.memory: dict[int, int] = {}
        self._out = b""
        self._in = b""
        self.erased = False
        self.started: int | None = None
        self.synced = False
        """Synced, after which 0x7F is a command's first byte, as on the part."""
        self.writes: list[int] = []
        """Each write's address, in order."""

    def reset_input_buffer(self) -> None:
        self._out = b""

    def flush(self) -> None:
        pass

    def read(self, size: int, /) -> bytes:
        data, self._out = self._out[:size], self._out[size:]
        return data

    def write(self, data: bytes, /) -> None:
        for b in data:
            self._in += bytes([b])
            self._step()

    def _refuse(self) -> None:
        self._in = b""
        self._out += bytes([NACK])

    def _step(self) -> None:
        if not self.synced and self._in[:1] == bytes([stm32boot.SYNC]):
            self.synced = True
            self._in = self._in[1:]
            self._out += bytes([ACK])
        if len(self._in) < 2:
            return
        code = self._in[0]
        if self._in[1] != code ^ 0xFF:
            self._refuse()
            return
        body = self._in[2:]
        if code == stm32boot.GET_ID:
            self._in = b""
            self._out += bytes([ACK, 1]) + PRODUCT_ID.to_bytes(2, "big") + bytes([ACK])
        elif code == stm32boot.EXTENDED_ERASE:
            self._out += bytes([ACK]) if not body else b""
            if len(body) == 3 and body[:2] == stm32boot.MASS_ERASE:
                self.memory.clear()
                self.erased = True
                self._in = b""
                self._out += bytes([ACK])
            elif len(body) == 5 and body[:2] == ONE_PAGE:
                if stm32boot.xor(body):
                    self._refuse()
                    return
                start = FLASH + int.from_bytes(body[2:4], "big") * stm32boot.PAGE_BYTES
                for address in range(start, start + stm32boot.PAGE_BYTES):
                    self.memory.pop(address, None)
                self._in = b""
                self._out += bytes([ACK])
        elif code == stm32boot.GO:
            if not body:
                self._out += bytes([ACK])
            elif len(body) == 5:
                self.started = int.from_bytes(body[:4], "big")
                self._in = b""
                self._out += bytes([ACK])
        elif code == stm32boot.WRITE_MEMORY:
            self._memory_op(body, write=True)
        elif code == stm32boot.READ_MEMORY:
            self._memory_op(body, write=False)

    def _written(self, address: int, data: bytes) -> bytes:
        """What a write of `data` at `address` leaves in flash."""
        return data

    def _memory_op(self, body: bytes, write: bool) -> None:
        if not body:
            self._out += bytes([ACK])
            return
        if len(body) < 5:
            return
        if len(body) == 5:
            if stm32boot.xor(body):
                self._refuse()
            else:
                self._out += bytes([ACK])
            return
        address = int.from_bytes(body[:4], "big")
        count = body[5] + 1
        if write:
            if len(body) < 5 + 1 + count + 1:
                return
            if stm32boot.xor(body[5:]):
                self._refuse()
                return
            data = self._written(address, body[6 : 6 + count])
            self.writes.append(address)
            for i, b in enumerate(data):
                self.memory[address + i] = b
            self._out += bytes([ACK])
        else:
            if len(body) < 7:
                return
            self._out += bytes([ACK]) + bytes(
                self.memory.get(address + i, stm32boot.ERASED) for i in range(count)
            )
        self._in = b""


def flashed(fake: FakeBootloader) -> bytes:
    """The image's span of `fake`'s flash."""
    return bytes(fake.memory.get(FLASH + i, stm32boot.ERASED) for i in range(IMAGE_BYTES))


def test_checksums_and_frames() -> None:
    assert stm32boot.address_frame(FLASH) == b"\x08\x00\x00\x00\x08"
    assert stm32boot.write_frame(b"\x01\x02\x03\x04") == b"\x03\x01\x02\x03\x04\x07"
    assert stm32boot.padded(b"\x01") == b"\x01\xff\xff\xff"


def test_id_and_flash_and_verify() -> None:
    fake = FakeBootloader()
    boot = Bootloader(fake)
    boot.connect()
    assert boot.product_id() == PRODUCT_ID
    boot.flash(IMAGE)
    assert fake.erased
    assert flashed(fake) == IMAGE
    assert fake.timeout == stm32boot.READ_TIMEOUT_S
    boot.go(FLASH)
    assert fake.started == FLASH


def test_the_vector_table_is_written_last() -> None:
    fake = FakeBootloader()
    Bootloader(fake).flash(IMAGE)
    assert fake.writes == [*BODY_WRITES, FLASH]


def test_a_failed_verify_leaves_the_vector_table_erased() -> None:
    class Corrupting(FakeBootloader):
        def _written(self, address: int, data: bytes) -> bytes:
            return bytes(b ^ 0xFF for b in data) if address == BODY_WRITES[-1] else data

    fake = Corrupting()
    with pytest.raises(BootloaderError):
        Bootloader(fake).flash(IMAGE)
    assert FLASH not in fake.memory


def test_a_silent_port_is_reported() -> None:
    class Silent(FakeBootloader):
        def write(self, data: bytes, /) -> None:
            pass

    with pytest.raises(BootloaderError):
        Bootloader(Silent()).connect()


class FakePort:
    """A serial port that answers each write with `answer`."""

    def __init__(self, answer: bytes) -> None:
        self.timeout: float | None = stm32boot.ECHO_READ_TIMEOUT_S
        self.written = b""
        self._answer = answer
        self._pending = b""

    def reset_input_buffer(self) -> None:
        self._pending = b""

    def write(self, data: bytes) -> None:
        self.written += data
        self._pending += self._answer

    def flush(self) -> None:
        pass

    def read(self, n: int) -> bytes:
        out, self._pending = self._pending[:n], self._pending[n:]
        return out


def test_the_knock_and_its_echo() -> None:
    assert oncore.BOOTLOADER_KNOCK == b"@@ZbLOAD" + bytes([oncore.checksum(b"ZbLOAD")]) + b"\r\n"
    echoed = FakePort(oncore.BOOTLOADER_KNOCK)
    assert stm32boot.knocked(echoed)
    assert echoed.written == oncore.BOOTLOADER_KNOCK
    assert not stm32boot.knocked(FakePort(b""), wait_s=ECHO_GIVE_UP_S)


IDENTITY = "ONCORE-BUILD fe3802acd01d vp 20261121"
"""A release image's build identity."""


def flashed_identity(fake: FakeBootloader, offset: int) -> None:
    """`IDENTITY`, NUL-padded as the firmware has it, at `offset` into flash."""
    stored = IDENTITY.encode().ljust(stm32boot.BUILD_ID_LEN, b"\0")
    for i, b in enumerate(stored):
        fake.memory[FLASH + offset + i] = b


@pytest.mark.parametrize(
    "offset",
    [
        IMAGE_BYTES,
        stm32boot.CHUNK - len(stm32boot.BUILD_TAG) // 2,
        stm32boot.CHUNK - len(IDENTITY) // 2,
    ],
    ids=["in a chunk", "tag across chunks", "identity across chunks"],
)
def test_the_build_identity_is_read_from_flash(offset: int) -> None:
    fake = FakeBootloader()
    flashed_identity(fake, offset)
    assert Bootloader(fake).build_identity() == IDENTITY


def test_flash_without_a_build_identity() -> None:
    assert Bootloader(FakeBootloader()).build_identity() is None


class FakeRelay(FakeBootloader):
    """The relay and the board behind it: the knock echoed at 9600 8N1, then, after a break,
    the bootloader at the relay's second setting."""

    def __init__(self, switched: bytes = b"E") -> None:
        super().__init__()
        self._switched = switched
        self._late = b""
        self._break = False
        self._baudrate = stm32boot.ONCORE_BAUD
        self._parity = serial.PARITY_NONE
        self.breaks = 0
        self.before_switch = b""
        self.settings_at_sync: tuple[int, str] | None = None

    @property
    def break_condition(self) -> bool:
        return self._break

    @break_condition.setter
    def break_condition(self, on: bool) -> None:
        if self._break and not on:
            self.breaks += 1
            self._out += self._switched
        self._break = on

    @property
    def baudrate(self) -> int:
        return self._baudrate

    @baudrate.setter
    def baudrate(self, rate: int) -> None:
        assert not self._break, "the rate changed during a break"
        self._baudrate = rate

    @property
    def parity(self) -> str:
        return self._parity

    @parity.setter
    def parity(self, parity: str) -> None:
        assert not self._break, "the parity changed during a break"
        self._parity = parity

    def late(self, data: bytes) -> None:
        """`data` arriving after the input was flushed, ahead of the bootloader's answers."""
        self._late = data

    def reset_input_buffer(self) -> None:
        super().reset_input_buffer()
        self._out, self._late = self._late, b""

    def write(self, data: bytes, /) -> None:
        if self.breaks == 0:
            self.before_switch += data
            if self.before_switch.endswith(oncore.BOOTLOADER_KNOCK):
                self._out += oncore.BOOTLOADER_KNOCK
            return
        assert not self._break
        if self.settings_at_sync is None:
            self.settings_at_sync = (self.baudrate, self.parity)
        super().write(data)


def test_the_relay_knocks_switches_and_reaches_the_bootloader() -> None:
    relay = FakeRelay()
    flashed_identity(relay, 0)
    boot = stm32boot.relay_bootloader(relay)
    assert relay.before_switch == stm32boot.RELAY_FILLER + oncore.BOOTLOADER_KNOCK
    assert relay.breaks == 1
    assert not relay.break_condition
    assert stm32boot.run(boot, "id", None, go=True)
    assert relay.settings_at_sync == (stm32boot.RELAY_BAUD, serial.PARITY_EVEN)
    assert relay.started == FLASH


def test_the_relay_stops_without_the_echo() -> None:
    class Unanswered(FakeRelay):
        def write(self, data: bytes, /) -> None:
            self.before_switch += data

    relay = Unanswered()
    with pytest.raises(BootloaderError):
        stm32boot.relay_bootloader(relay, wait_s=ECHO_GIVE_UP_S)
    assert relay.breaks == 0


def test_a_garbled_switch_byte_late_is_passed_over() -> None:
    relay = FakeRelay(switched=GARBLED_SWITCH)
    flashed_identity(relay, 0)
    boot = stm32boot.relay_bootloader(relay)
    relay.late(GARBLED_SWITCH)
    assert stm32boot.run(boot, "id", None, go=True)
    assert relay.started == FLASH


def test_the_relay_writes(tmp_path: Path) -> None:
    image = tmp_path / "oncore-fw.bin"
    image.write_bytes(IMAGE)
    relay = FakeRelay()
    assert stm32boot.run(stm32boot.relay_bootloader(relay), "write", image, go=True)
    assert flashed(relay) == IMAGE
    assert relay.started == FLASH


def broken_off(command: bytes) -> FakeBootloader:
    """A synced bootloader left partway through `command`, its answers so far lost."""
    fake = FakeBootloader()
    Bootloader(fake).connect()
    fake.write(command)
    fake.reset_input_buffer()
    return fake


WRITE = bytes([stm32boot.WRITE_MEMORY, stm32boot.WRITE_MEMORY ^ 0xFF])
WRITE_AT = WRITE + stm32boot.address_frame(FLASH + stm32boot.CHUNK)
WHOLE_WRITE = WRITE_AT + stm32boot.write_frame(IMAGE[: stm32boot.CHUNK])


@pytest.mark.parametrize(
    "command",
    [
        b"",
        WRITE[:1],
        WRITE,
        WRITE_AT[:-2],
        WRITE_AT,
        WHOLE_WRITE[: len(WRITE_AT) + 1],
        WHOLE_WRITE[:-1],
        WHOLE_WRITE,
    ],
    ids=["none", "code", "command", "address", "addressed", "count", "data", "whole"],
)
def test_a_write_broken_off_anywhere_is_ended_and_the_image_written(command: bytes) -> None:
    fake = broken_off(command)
    boot = Bootloader(fake)
    boot.connect()
    assert boot.product_id() == PRODUCT_ID
    boot.flash(IMAGE)
    assert flashed(fake) == IMAGE


def in_bootloader(switched: bool) -> FakeRelay:
    """A relay whose board a run left in its bootloader; `switched` as that run left it, else
    started anew."""
    relay = FakeRelay()
    relay.breaks = int(switched)
    return relay


@pytest.mark.parametrize("setting", list(stm32boot.RelaySetting))
def test_a_resume_sends_no_knock_and_breaks_only_an_unswitched_relay(
    setting: stm32boot.RelaySetting, tmp_path: Path
) -> None:
    image = tmp_path / "oncore-fw.bin"
    image.write_bytes(IMAGE)
    relay = in_bootloader(setting is stm32boot.RelaySetting.SWITCHED)
    boot = stm32boot.relay_bootloader(relay, setting)
    assert relay.before_switch == b""
    assert relay.breaks == 1
    assert stm32boot.run(boot, "write", image, go=True)
    assert relay.settings_at_sync == (stm32boot.RELAY_BAUD, serial.PARITY_EVEN)
    assert flashed(relay) == IMAGE
    assert relay.started == FLASH


@pytest.mark.parametrize("action", ["id", "build"])
def test_a_board_with_no_firmware_is_kept_in_its_bootloader(action: str) -> None:
    relay = in_bootloader(switched=True)
    flashed_identity(relay, IMAGE_BYTES)
    boot = stm32boot.relay_bootloader(relay, stm32boot.RelaySetting.SWITCHED)
    with pytest.raises(BootloaderError, match="no firmware"):
        stm32boot.run(boot, action, None, go=True)
    assert relay.started is None


def test_a_url_opens_with_its_settings() -> None:
    with stm32boot.open_port("loop://", stm32boot.RELAY_BAUD, serial.PARITY_EVEN) as port:
        assert (port.baudrate, port.parity) == (stm32boot.RELAY_BAUD, serial.PARITY_EVEN)
        assert port.timeout == stm32boot.READ_TIMEOUT_S


def test_resume_is_refused_without_the_relay(monkeypatch: pytest.MonkeyPatch) -> None:
    monkeypatch.setattr("sys.argv", ["stm32boot.py", "id", "--resume", "switched", "loop://"])
    with pytest.raises(SystemExit):
        stm32boot.main()


def test_a_lost_link_says_how_to_go_back(
    monkeypatch: pytest.MonkeyPatch, capsys: pytest.CaptureFixture[str]
) -> None:
    def refused(*_: object, **__: object) -> serial.Serial:
        raise serial.SerialException("connection failed")

    monkeypatch.setattr(stm32boot, "open_port", refused)
    monkeypatch.setattr("sys.argv", ["stm32boot.py", "id", "--relay", "rfc2217://localhost:1"])
    assert stm32boot.main() == 1
    assert "--resume switched" in capsys.readouterr().err


MODEL_RECORDS = {
    Model.VP: b"ONCORE-MODEL\x00\xff\xff\xff",
    Model.Z3817A: b"ONCORE-MODEL\x01\xfe\xff\xff",
    Model.UT_PLUS: b"ONCORE-MODEL\x02\xfd\xff\xff",
    Model.VP_SIX: b"ONCORE-MODEL\x03\xfc\xff\xff",
}
"""The records as the firmware reads them (`oncore-core/src/personality.rs`'s tests)."""
AWARE_IDENTITY = "ONCORE-BUILD c55480969a82 models 20261225"
"""The build identity of firmware that takes its model from flash."""


def image_with(identity: str) -> bytes:
    """`IMAGE` with a build identity after it, as firmware has one."""
    return IMAGE + identity.encode().ljust(stm32boot.BUILD_ID_LEN, b"\0")


def record_in(fake: FakeBootloader) -> bytes:
    """The model record's span of `fake`'s flash."""
    return bytes(
        fake.memory.get(stm32boot.MODEL_ADDRESS + i, stm32boot.ERASED)
        for i in range(stm32boot.MODEL_RECORD_LEN)
    )


def board(identity: str, model: Model | None = None) -> FakeBootloader:
    """A board flashed with firmware of `identity`, `model` set."""
    fake = FakeBootloader()
    Bootloader(fake).flash(image_with(identity), model)
    fake.erased = False
    return fake


def test_the_model_page_is_flash_s_last() -> None:
    assert stm32boot.MODEL_ADDRESS == 0x0803_F800


@pytest.mark.parametrize("model", list(Model))
def test_a_model_is_set_with_the_firmware_left_alone(model: Model) -> None:
    fake = board(AWARE_IDENTITY, Model.UT_PLUS)
    assert stm32boot.run(Bootloader(fake), "model", None, go=True, model=model)
    assert record_in(fake) == MODEL_RECORDS[model]
    assert not fake.erased
    assert flashed(fake) == IMAGE
    assert fake.started == FLASH


def test_a_model_is_read(capsys: pytest.CaptureFixture[str]) -> None:
    assert stm32boot.run(Bootloader(board(AWARE_IDENTITY, Model.Z3817A)), "model", None, go=False)
    assert "its model: z3817a" in capsys.readouterr().out
    assert stm32boot.run(Bootloader(board(AWARE_IDENTITY)), "model", None, go=False)
    assert "its model: none set" in capsys.readouterr().out


def test_a_damaged_record_is_none() -> None:
    fake = board(AWARE_IDENTITY, Model.Z3817A)
    fake.memory[stm32boot.MODEL_ADDRESS + len(stm32boot.MODEL_TAG)] ^= 1
    assert Bootloader(fake).model() is None


def test_firmware_that_takes_no_model_is_not_given_one_and_starts_again(
    capsys: pytest.CaptureFixture[str],
) -> None:
    fake = board(IDENTITY)
    assert not stm32boot.run(Bootloader(fake), "model", None, go=True, model=Model.Z3817A)
    assert "refused: its firmware takes no model" in capsys.readouterr().err
    assert fake.started == FLASH
    assert record_in(fake) == bytes([stm32boot.ERASED]) * stm32boot.MODEL_RECORD_LEN


@pytest.mark.parametrize(
    ("held", "asked", "after"),
    [
        (None, None, None),
        (Model.Z3817A, None, Model.Z3817A),
        (None, Model.UT_PLUS, Model.UT_PLUS),
        (Model.Z3817A, Model.VP, Model.VP),
    ],
    ids=["none", "kept", "set", "changed"],
)
def test_a_write_keeps_the_model_or_sets_it(
    tmp_path: Path, held: Model | None, asked: Model | None, after: Model | None
) -> None:
    fake = board(AWARE_IDENTITY, held)
    image = tmp_path / "image.bin"
    image.write_bytes(image_with(AWARE_IDENTITY))
    assert stm32boot.run(Bootloader(fake), "write", image, go=False, model=asked)
    assert fake.erased
    assert Bootloader(fake).model() is after
    assert fake.writes[-1] == FLASH


def test_an_image_that_takes_no_model_drops_it_and_says_so(
    tmp_path: Path, capsys: pytest.CaptureFixture[str]
) -> None:
    fake = board(AWARE_IDENTITY, Model.Z3817A)
    image = tmp_path / "image.bin"
    image.write_bytes(image_with(IDENTITY))
    assert not stm32boot.run(Bootloader(fake), "write", image, go=True, model=Model.VP)
    assert "refused: the image takes no model" in capsys.readouterr().err
    assert not fake.erased
    assert fake.started == FLASH
    assert stm32boot.run(Bootloader(fake), "write", image, go=False)
    assert Bootloader(fake).model() is None
    assert "the setting is gone" in capsys.readouterr().out


def test_an_image_into_the_model_s_page_is_refused_before_the_erase(
    tmp_path: Path, capsys: pytest.CaptureFixture[str]
) -> None:
    fake = board(AWARE_IDENTITY, Model.Z3817A)
    image = tmp_path / "image.bin"
    image.write_bytes(bytes(stm32boot.MODEL_ADDRESS - FLASH + 1))
    assert not stm32boot.run(Bootloader(fake), "write", image, go=True)
    assert "runs into" in capsys.readouterr().err
    assert not fake.erased
    assert fake.started == FLASH
