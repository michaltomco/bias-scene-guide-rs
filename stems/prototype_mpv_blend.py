#!/usr/bin/env python3
"""PROTOTYPE (wayfinder #147): Live mpv target-instrument blend & 3-band EQ.

Throwaway self-contained Python 3 stdlib script (no venv/third-party deps).
Answers:
  Does live blending of `Isolated <Instrument>` back into `No <Instrument>`
  with a phase-coherent 3-band EQ (Lows / Mids / Highs) in `mpv` meaningfully
  improve practice mixes on dense/loud sections without comb-filtering or
  extra files on disk?

Structure:
  1. Pure liftable DSP & `lavfi-complex` builder (zero I/O, ready to port to Rust `src/mpv/`).
  2. Benchmark & local-song clip catalog discovery.
  3. Real `mpv` Unix IPC engine matching `src/mpv/transport.rs` semantics.
  4. Stdlib `ThreadingHTTPServer` + single-file dark-mode studio UI.

Run:
  python3 stems/prototype_mpv_blend.py --port 8765 --ao pipewire
"""

from __future__ import annotations

import argparse
import atexit
import dataclasses
from dataclasses import dataclass
from http import HTTPStatus
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import math
import os
from pathlib import Path
import signal
import socket
import subprocess
import sys
import threading
import time
from typing import Any
from urllib.parse import urlparse
import webbrowser

# ---------------------------------------------------------------------------
# 1. Pure liftable DSP & lavfi-complex builder
# ---------------------------------------------------------------------------

VALID_MODES = ("no_inst", "blend", "full", "isolated", "isolated_eq")
VALID_TOPOLOGIES = ("fir", "iir", "raw")
INSTRUMENTS = ("bass", "guitar", "vocals", "drums")

DEFAULT_CROSSOVERS: dict[str, tuple[float, float]] = {
    "bass": (250.0, 1800.0),
    "guitar": (250.0, 2200.0),
    "vocals": (300.0, 3000.0),
    "drums": (180.0, 3500.0),
}

PRESETS: list[dict[str, Any]] = [
    {
        "id": "off",
        "label": "Off (No Inst)",
        "mode": "no_inst",
        "blend": 0.0,
        "lows": 1.0,
        "mids": 1.0,
        "highs": 1.0,
    },
    {
        "id": "full_null",
        "label": "Full Null Check (100% Flat)",
        "mode": "blend",
        "blend": 1.0,
        "lows": 1.0,
        "mids": 1.0,
        "highs": 1.0,
    },
    {
        "id": "ghost_guide",
        "label": "Ghost Guide (25% Flat)",
        "mode": "blend",
        "blend": 0.25,
        "lows": 1.0,
        "mids": 1.0,
        "highs": 1.0,
    },
    {
        "id": "bass_pick",
        "label": "Bass Pick Attack",
        "mode": "blend",
        "blend": 0.80,
        "lows": 0.0,
        "mids": 0.20,
        "highs": 1.0,
        "f1": 250.0,
        "f2": 1800.0,
    },
    {
        "id": "guitar_presence",
        "label": "Guitar Presence",
        "mode": "blend",
        "blend": 0.65,
        "lows": 0.0,
        "mids": 0.40,
        "highs": 1.0,
        "f1": 250.0,
        "f2": 2200.0,
    },
    {
        "id": "vocal_cue",
        "label": "Vocal Cue",
        "mode": "blend",
        "blend": 0.50,
        "lows": 0.0,
        "mids": 0.35,
        "highs": 0.70,
        "f1": 300.0,
        "f2": 3000.0,
    },
    {
        "id": "sub_anchor",
        "label": "Sub Anchor",
        "mode": "blend",
        "blend": 0.60,
        "lows": 1.0,
        "mids": 0.0,
        "highs": 0.0,
        "f1": 250.0,
        "f2": 1800.0,
    },
]


def _clamp(val: float, lo: float, hi: float, default: float) -> float:
    if not isinstance(val, (int, float)) or not math.isfinite(val):
        return default
    return max(lo, min(hi, float(val)))


@dataclass(frozen=True)
class BlendParams:
    mode: str = "blend"
    topology: str = "fir"
    blend: float = 0.80
    lows: float = 0.0
    mids: float = 0.20
    highs: float = 1.0
    f1: float = 250.0
    f2: float = 1800.0
    fir_delay_sec: float = 0.020
    oct_width: float = 0.5
    native_bypass: bool = False

    def normalized(self) -> "BlendParams":
        mode = self.mode if self.mode in VALID_MODES else "blend"
        topo = self.topology if self.topology in VALID_TOPOLOGIES else "fir"
        f1 = _clamp(self.f1, 80.0, 800.0, 250.0)
        f2 = _clamp(self.f2, max(800.0, f1 * 1.4), 6000.0, 1800.0)
        return BlendParams(
            mode=mode,
            topology=topo,
            blend=_clamp(self.blend, 0.0, 1.0, 0.80),
            lows=_clamp(self.lows, 0.0, 1.5, 0.0),
            mids=_clamp(self.mids, 0.0, 1.5, 0.20),
            highs=_clamp(self.highs, 0.0, 1.5, 1.0),
            f1=f1,
            f2=f2,
            fir_delay_sec=_clamp(self.fir_delay_sec, 0.005, 0.050, 0.020),
            oct_width=_clamp(self.oct_width, 0.15, 1.5, 0.5),
            native_bypass=bool(self.native_bypass),
        )

    def with_updates(self, patch: dict[str, Any]) -> "BlendParams":
        data = dataclasses.asdict(self)
        for key in (
            "mode",
            "topology",
            "blend",
            "lows",
            "mids",
            "highs",
            "f1",
            "f2",
            "fir_delay_sec",
            "oct_width",
            "native_bypass",
        ):
            if key in patch:
                data[key] = patch[key]
        return BlendParams(**data).normalized()

    def to_dict(self) -> dict[str, Any]:
        return dataclasses.asdict(self)


def build_fir_gain_expr(
    lows: float,
    mids: float,
    highs: float,
    f1: float,
    f2: float,
    oct_w: float = 0.5,
) -> str:
    """Return ffmpeg firequalizer dB gain expression with partition-of-unity.

    Uses smooth raised-cosine transitions in log2 frequency so w_lo + w_mid + w_hi == 1
    at every frequency. Flat (1, 1, 1) nulls to ~-144 dBFS against full.flac.
    """
    l1 = math.log2(max(f1, 1.0))
    l2 = math.log2(max(f2, f1 * 1.4))
    u1 = f"clip((log(max(f\\,1))/log(2)-{l1:.6f})/{oct_w:.4f}+0.5\\,0\\,1)"
    u2 = f"clip((log(max(f\\,1))/log(2)-{l2:.6f})/{oct_w:.4f}+0.5\\,0\\,1)"
    s1 = f"(0.5-0.5*cos(PI*{u1}))"
    s2 = f"(0.5-0.5*cos(PI*{u2}))"
    amp = (
        f"({lows:.6f}*(1-{s1})"
        f"+{mids:.6f}*{s1}*(1-{s2})"
        f"+{highs:.6f}*{s2})"
    )
    return f"20*log(max(1e-5\\,{amp}))/log(10)"


def _gain_to_db(gain_lin: float) -> float:
    if gain_lin <= 0.001:
        return -30.0
    return max(-30.0, 20.0 * math.log10(gain_lin))


def build_iir_chain(
    lows: float,
    mids: float,
    highs: float,
    f1: float,
    f2: float,
) -> str:
    """Return ffmpeg minimum-phase biquad 3-band EQ chain."""
    db_lo = _gain_to_db(lows)
    db_mid = _gain_to_db(mids)
    db_hi = _gain_to_db(highs)
    f_mid = math.sqrt(max(f1, 1.0) * max(f2, f1 * 1.4))
    oct_span = math.log2(max(f2, f1 * 1.4) / max(f1, 1.0))
    return (
        f"bass=g={db_lo:.2f}:f={f1:.1f}:t=q:w=0.707,"
        f"equalizer=g={db_mid:.2f}:f={f_mid:.1f}:t=o:w={oct_span:.2f},"
        f"treble=g={db_hi:.2f}:f={f2:.1f}:t=q:w=0.707"
    )


def build_lavfi_complex(
    full_aid: int,
    no_aid: int,
    iso_aid: int,
    params: BlendParams,
    sample_rate: int = 48000,
) -> tuple[str | None, int | None, int]:
    """Build `(lavfi_complex, direct_aid, latency_samples)`.

    CRITICAL: Never use `firequalizer` `zero_phase=on` with `amix`; `amix` does not
    honor the negative PTS shift, causing a 960-sample (-14.8 dBFS) comb filter.
    Always use `zero_phase=off` paired with `adelay=<d_samp>S:all=1` on the dry path
    (and on `full`/`no_inst`/`isolated` in FIR mode to avoid a 20 ms jump on A/B).
    """
    p = params.normalized()
    sr = max(8000, int(sample_rate))

    if p.native_bypass and p.mode in ("full", "no_inst", "isolated"):
        aid_lookup = {
            "full": full_aid,
            "no_inst": no_aid,
            "isolated": iso_aid,
        }
        return (None, aid_lookup[p.mode], 0)

    d_samp = int(round(p.fir_delay_sec * sr))
    fir_lat = d_samp if p.topology == "fir" else 0

    if p.mode == "no_inst":
        if p.topology == "fir":
            return (f"[aid{no_aid}]adelay={d_samp}S:all=1[ao]", None, fir_lat)
        return (f"[aid{no_aid}]acopy[ao]", None, 0)

    if p.mode == "full":
        if p.topology == "fir":
            return (f"[aid{full_aid}]adelay={d_samp}S:all=1[ao]", None, fir_lat)
        return (f"[aid{full_aid}]acopy[ao]", None, 0)

    if p.mode == "isolated":
        if p.topology == "fir":
            return (f"[aid{iso_aid}]adelay={d_samp}S:all=1[ao]", None, fir_lat)
        return (f"[aid{iso_aid}]acopy[ao]", None, 0)

    if p.mode == "isolated_eq":
        if p.topology == "fir":
            expr = build_fir_gain_expr(p.lows, p.mids, p.highs, p.f1, p.f2, p.oct_width)
            return (
                f"[aid{iso_aid}]firequalizer=delay={p.fir_delay_sec:.6f}"
                f":zero_phase=off:wfunc=hann:gain='{expr}'[ao]",
                None,
                d_samp,
            )
        if p.topology == "iir":
            iir = build_iir_chain(p.lows, p.mids, p.highs, p.f1, p.f2)
            return (f"[aid{iso_aid}]{iir}[ao]", None, 0)
        return (f"[aid{iso_aid}]acopy[ao]", None, 0)

    # mode == "blend"
    w = p.blend
    if p.topology == "fir":
        expr = build_fir_gain_expr(p.lows, p.mids, p.highs, p.f1, p.f2, p.oct_width)
        graph = (
            f"[aid{no_aid}]adelay={d_samp}S:all=1[nb];"
            f"[aid{iso_aid}]firequalizer=delay={p.fir_delay_sec:.6f}"
            f":zero_phase=off:wfunc=hann:gain='{expr}'[iso];"
            f"[nb][iso]amix=inputs=2:normalize=0:weights='1 {w:.6f}'[ao]"
        )
        return (graph, None, d_samp)

    if p.topology == "iir":
        iir = build_iir_chain(p.lows, p.mids, p.highs, p.f1, p.f2)
        graph = (
            f"[aid{iso_aid}]{iir}[iso];"
            f"[aid{no_aid}][iso]amix=inputs=2:normalize=0:weights='1 {w:.6f}'[ao]"
        )
        return (graph, None, 0)

    # raw flat blend
    graph = (
        f"[aid{no_aid}][aid{iso_aid}]amix=inputs=2:normalize=0:weights='1 {w:.6f}'[ao]"
    )
    return (graph, None, 0)


def transpose_af_spec(semitones: int) -> str | None:
    """Match Fretline's `src/mpv/mod.rs` rubberband transpose filter."""
    s = max(-12, min(12, int(semitones)))
    if s == 0:
        return None
    scale = 2.0 ** (s / 12.0)
    return f"@transpose:rubberband=engine=finer:formant=preserved:pitch-scale={scale:.8f}"


def eval_fir_curve(
    lows: float,
    mids: float,
    highs: float,
    f1: float,
    f2: float,
    oct_w: float = 0.5,
    n_points: int = 128,
) -> list[tuple[float, float]]:
    """Evaluate the exact raised-cosine 3-band magnitude curve on [20 Hz, 20 kHz]."""
    l1 = math.log2(max(f1, 1.0))
    l2 = math.log2(max(f2, f1 * 1.4))
    log_min = math.log10(20.0)
    log_max = math.log10(20000.0)
    pts: list[tuple[float, float]] = []
    for i in range(n_points):
        t = i / max(1, n_points - 1)
        freq = 10.0 ** (log_min + t * (log_max - log_min))
        lf = math.log2(max(freq, 1.0))
        u1 = max(0.0, min(1.0, (lf - l1) / oct_w + 0.5))
        u2 = max(0.0, min(1.0, (lf - l2) / oct_w + 0.5))
        s1 = 0.5 - 0.5 * math.cos(math.pi * u1)
        s2 = 0.5 - 0.5 * math.cos(math.pi * u2)
        amp = lows * (1.0 - s1) + mids * s1 * (1.0 - s2) + highs * s2
        pts.append((freq, amp))
    return pts


# ---------------------------------------------------------------------------
# 2. Clip catalog discovery
# ---------------------------------------------------------------------------

def _available_instruments(folder: Path) -> list[str]:
    if not (folder / "full.flac").is_file():
        return []
    out: list[str] = []
    for inst in INSTRUMENTS:
        if (folder / f"{inst}.flac").is_file() and (folder / f"no_{inst}.flac").is_file():
            out.append(inst)
    return out


def discover_catalog() -> list[dict[str, Any]]:
    home = Path.home()
    bench = home / ".local/share/bias-stems/benchmarks/wayfinder-124/shootout/renders"
    playalong = home / "Documents/BIAS-FX2/playalong"
    entries: list[dict[str, Any]] = []

    def add_group(pattern_root: Path, subdir: str | None, group_label: str, group_key: str) -> None:
        if not pattern_root.is_dir():
            return
        found: list[dict[str, Any]] = []
        for child in sorted(pattern_root.iterdir()):
            if not child.is_dir():
                continue
            target = (child / subdir) if subdir else child
            insts = _available_instruments(target)
            if not insts:
                continue
            name = child.name
            found.append(
                {
                    "id": f"{group_key}:{name}",
                    "name": name,
                    "group": group_label,
                    "group_key": group_key,
                    "path": str(target),
                    "instruments": insts,
                }
            )
        # Prioritize pneuma__loud_climax and periphery-marigold__loud first.
        priority = {"pneuma__loud_climax": 0, "periphery-marigold__loud": 1}
        found.sort(key=lambda e: (priority.get(e["name"], 10), e["name"]))
        entries.extend(found)

    add_group(bench / "round3a_blends", "blend_sub_bs4_sw_softmax", "Round 3A SOTA", "r3a")
    add_group(bench / "pass1_sota", "cand_d_3stage_cascade", "Pass 1 SOTA (incl. Vocals)", "p1s")
    add_group(playalong, None, "Local Song [legacy pre-DSP-fix]", "local")
    return entries


# ---------------------------------------------------------------------------
# 3. Real mpv Unix IPC engine
# ---------------------------------------------------------------------------

class MpvBlendEngine:
    def __init__(self, ao: str = "pipewire") -> None:
        self.ao = ao
        self.catalog = discover_catalog()
        self._catalog_by_id = {c["id"]: c for c in self.catalog}
        self._sock_path = Path(
            os.environ.get("XDG_RUNTIME_DIR", "/tmp")
        ) / f"fretline-proto-147-{os.getpid()}.sock"
        self._proc: subprocess.Popen[bytes] | None = None
        self._sock: socket.socket | None = None
        self._rfile: Any = None
        self._req_id = 0
        self._lock = threading.Lock()
        self._shutdown = False

        # Live state
        self.clip_id: str | None = None
        self.instrument: str = "bass"
        self.params = BlendParams()
        self.full_aid: int = 1
        self.no_aid: int = 2
        self.iso_aid: int = 3
        self.sample_rate: int = 48000
        self.duration: float = 0.0
        self.volume: float = 70.0
        self.speed: float = 1.0
        self.transpose: int = 0
        self.loop_a: float | None = None
        self.loop_b: float | None = None
        self.last_lavfi: str | None = None
        self.last_direct_aid: int | None = None
        self.last_latency_samples: int = 0
        self.last_ipc_ms: float = 0.0
        self.last_error: str | None = None

    def start(self) -> None:
        with self._lock:
            self._ensure_started_locked()

    def _ensure_started_locked(self) -> None:
        if self._proc is not None and self._proc.poll() is None and self._sock_path.exists():
            return
        self._close_sock_locked()
        try:
            if self._sock_path.exists():
                self._sock_path.unlink()
        except OSError:
            pass

        cmd = [
            "mpv",
            "--no-video",
            "--no-terminal",
            "--no-config",
            "--idle=yes",
            "--keep-open=yes",
            f"--ao={self.ao}",
            "--audio-buffer=0.05",
            "--audio-client-name=Fretline-Blend-Proto",
            "--audio-pitch-correction=yes",
            "--loop-file=inf",
            f"--volume={self.volume:.1f}",
            f"--speed={self.speed:.4f}",
            f"--input-ipc-server={self._sock_path}",
        ]
        self._proc = subprocess.Popen(
            cmd,
            stdin=subprocess.DEVNULL,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
        )
        for _ in range(60):
            if self._sock_path.exists():
                res = self._send_locked(["get_property", "mpv-version"], timeout=0.3)
                if res is not None:
                    return
            time.sleep(0.05)
        raise RuntimeError(f"mpv IPC socket timed out at {self._sock_path}")

    def _close_sock_locked(self) -> None:
        if self._rfile is not None:
            try:
                self._rfile.close()
            except OSError:
                pass
            self._rfile = None
        if self._sock is not None:
            try:
                self._sock.close()
            except OSError:
                pass
            self._sock = None

    def _connect_locked(self, timeout: float) -> None:
        if self._sock is not None:
            self._sock.settimeout(timeout)
            return
        s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        s.settimeout(timeout)
        s.connect(str(self._sock_path))
        self._sock = s
        self._rfile = s.makefile("rwb", buffering=0)

    def _send_locked(self, command: list[Any], timeout: float = 1.5) -> dict[str, Any] | None:
        self._req_id += 1
        rid = self._req_id
        payload = (json.dumps({"command": command, "request_id": rid}) + "\n").encode("utf-8")
        for attempt in range(2):
            try:
                self._connect_locked(timeout)
                assert self._rfile is not None
                self._rfile.write(payload)
                while True:
                    line = self._rfile.readline()
                    if not line:
                        raise ConnectionError("mpv IPC socket closed")
                    msg = json.loads(line.decode("utf-8"))
                    if "event" in msg:
                        continue
                    if msg.get("request_id") == rid:
                        return msg
            except socket.timeout:
                self._close_sock_locked()
                return None
            except (OSError, ConnectionError, ValueError):
                self._close_sock_locked()
                if attempt == 0 and self._proc is not None and self._proc.poll() is None:
                    continue
                return None
        return None

    def _record_err(self, res: dict[str, Any] | None, ctx: str) -> bool:
        if res is None:
            self.last_error = f"{ctx}: no IPC reply"
            return False
        err = res.get("error")
        if err and err != "success":
            self.last_error = f"{ctx}: {err}"
            return False
        self.last_error = None
        return True

    def load(self, clip_id: str, instrument: str, auto_play: bool = False) -> dict[str, Any]:
        entry = self._catalog_by_id.get(clip_id)
        if entry is None:
            raise ValueError(f"Unknown clip_id: {clip_id}")
        inst = instrument if instrument in entry["instruments"] else entry["instruments"][0]
        folder = Path(entry["path"])
        full_path = str(folder / "full.flac")
        no_path = str(folder / f"no_{inst}.flac")
        iso_path = str(folder / f"{inst}.flac")

        with self._lock:
            self._ensure_started_locked()
            self._send_locked(["set_property", "lavfi-complex", ""])
            self._send_locked(["set_property", "pause", True])
            self._send_locked(["set_property", "ab-loop-a", "no"])
            self._send_locked(["set_property", "ab-loop-b", "no"])
            self.loop_a = None
            self.loop_b = None

            res = self._send_locked(["loadfile", full_path, "replace"], timeout=2.0)
            if not self._record_err(res, "loadfile"):
                return self._snapshot_locked()

            dur = 0.0
            for _ in range(80):
                d_res = self._send_locked(["get_property", "duration"], timeout=0.3)
                tl_res = self._send_locked(["get_property", "track-list"], timeout=0.3)
                tracks = (tl_res or {}).get("data") or []
                has_internal = any(
                    t.get("type") == "audio" and not t.get("external") for t in tracks
                )
                if d_res and d_res.get("error") == "success" and d_res.get("data") and has_internal:
                    dur = float(d_res["data"])
                    if dur > 0:
                        break
                time.sleep(0.025)

            self._send_locked(["audio-add", no_path, "auto", f"No {inst.title()}"], timeout=2.0)
            self._send_locked(["audio-add", iso_path, "auto", inst.title()], timeout=2.0)

            tl_res = self._send_locked(["get_property", "track-list"], timeout=0.5)
            tracks = (tl_res or {}).get("data") or []
            full_aid, no_aid, iso_aid = 1, 2, 3
            for t in tracks:
                if t.get("type") != "audio":
                    continue
                tid = int(t.get("id", 0))
                if not t.get("external"):
                    full_aid = tid
                else:
                    fn = t.get("external-filename")
                    if fn == no_path:
                        no_aid = tid
                    elif fn == iso_path:
                        iso_aid = tid

            sr_res = self._send_locked(["get_property", "audio-params/samplerate"], timeout=0.3)
            sr = 48000
            if sr_res and sr_res.get("error") == "success" and sr_res.get("data"):
                sr = int(sr_res["data"])

            self.clip_id = clip_id
            self.instrument = inst
            self.full_aid = full_aid
            self.no_aid = no_aid
            self.iso_aid = iso_aid
            self.sample_rate = sr
            self.duration = dur

            self._send_locked(["set_property", "loop-file", "inf"])
            self._send_locked(["set_property", "volume", self.volume])
            self._send_locked(["set_property", "speed", self.speed])
            self._apply_transpose_locked()
            self._apply_params_locked(self.params)
            if auto_play:
                self._send_locked(["set_property", "pause", False])
            return self._snapshot_locked()

    def _apply_transpose_locked(self) -> None:
        spec = transpose_af_spec(self.transpose)
        if spec is None:
            self._send_locked(["af", "remove", "@transpose"])
        else:
            self._send_locked(["af", "add", spec])

    def _apply_params_locked(self, params: BlendParams) -> None:
        p = params.normalized()
        self.params = p
        graph, direct_aid, lat_samples = build_lavfi_complex(
            self.full_aid, self.no_aid, self.iso_aid, p, self.sample_rate
        )
        t0 = time.monotonic()
        if graph is None:
            r1 = self._send_locked(["set_property", "lavfi-complex", ""])
            r2 = self._send_locked(["set_property", "aid", direct_aid or self.full_aid])
            self.last_ipc_ms = (time.monotonic() - t0) * 1000.0
            ok = self._record_err(r1, "clear lavfi-complex")
            if ok:
                self._record_err(r2, "set aid")
        else:
            res = self._send_locked(["set_property", "lavfi-complex", graph], timeout=1.5)
            self.last_ipc_ms = (time.monotonic() - t0) * 1000.0
            self._record_err(res, "set lavfi-complex")
        self.last_lavfi = graph
        self.last_direct_aid = direct_aid
        self.last_latency_samples = lat_samples

    def apply_params(self, patch: dict[str, Any]) -> dict[str, Any]:
        with self._lock:
            self._ensure_started_locked()
            next_p = self.params.with_updates(patch)
            self._apply_params_locked(next_p)
            return self._snapshot_locked()

    def transport(self, action: str, value: Any = None) -> dict[str, Any]:
        with self._lock:
            self._ensure_started_locked()
            if action == "play":
                self._record_err(self._send_locked(["set_property", "pause", False]), "play")
            elif action == "pause":
                self._record_err(self._send_locked(["set_property", "pause", True]), "pause")
            elif action == "toggle":
                cur = self._send_locked(["get_property", "pause"])
                paused = bool((cur or {}).get("data", True))
                self._record_err(self._send_locked(["set_property", "pause", not paused]), "toggle")
            elif action == "seek":
                target = max(0.0, float(value or 0.0))
                if self.duration > 0:
                    target = min(target, max(0.0, self.duration - 0.05))
                self._record_err(self._send_locked(["seek", target, "absolute", "exact"]), "seek")
            elif action == "volume":
                self.volume = _clamp(float(value), 0.0, 100.0, self.volume)
                self._record_err(self._send_locked(["set_property", "volume", self.volume]), "volume")
            elif action == "speed":
                self.speed = _clamp(float(value), 0.5, 1.5, self.speed)
                self._record_err(self._send_locked(["set_property", "speed", self.speed]), "speed")
            elif action == "transpose":
                self.transpose = max(-12, min(12, int(round(float(value or 0)))))
                self._apply_transpose_locked()
            elif action == "set_loop_a":
                pos = self._read_time_pos_locked()
                a = pos if value is None else max(0.0, float(value))
                self.loop_a = a
                self._record_err(self._send_locked(["set_property", "ab-loop-a", a]), "ab-loop-a")
            elif action == "set_loop_b":
                pos = self._read_time_pos_locked()
                b = pos if value is None else max(0.0, float(value))
                if self.loop_a is not None and b <= self.loop_a + 0.1:
                    b = self.loop_a + 0.5
                self.loop_b = b
                self._record_err(self._send_locked(["set_property", "ab-loop-b", b]), "ab-loop-b")
            elif action == "clear_loop":
                self.loop_a = None
                self.loop_b = None
                self._send_locked(["set_property", "ab-loop-a", "no"])
                self._send_locked(["set_property", "ab-loop-b", "no"])
                self.last_error = None
            else:
                raise ValueError(f"Unknown transport action: {action}")
            return self._snapshot_locked()

    def _read_time_pos_locked(self) -> float:
        res = self._send_locked(["get_property", "time-pos"], timeout=0.25)
        if res and res.get("error") == "success" and res.get("data") is not None:
            return float(res["data"])
        return 0.0

    def _snapshot_locked(self) -> dict[str, Any]:
        pos = self._read_time_pos_locked()
        p_res = self._send_locked(["get_property", "pause"], timeout=0.25)
        paused = bool((p_res or {}).get("data", True))
        clip = self._catalog_by_id.get(self.clip_id or "")
        return {
            "clip_id": self.clip_id,
            "clip_name": clip["name"] if clip else None,
            "clip_group": clip["group"] if clip else None,
            "available_instruments": clip["instruments"] if clip else [],
            "instrument": self.instrument,
            "sample_rate": self.sample_rate,
            "aids": {"full": self.full_aid, "no_inst": self.no_aid, "isolated": self.iso_aid},
            "params": self.params.to_dict(),
            "paused": paused,
            "time_pos": round(pos, 4),
            "duration": round(self.duration, 4),
            "volume": self.volume,
            "speed": self.speed,
            "transpose": self.transpose,
            "loop_a": self.loop_a,
            "loop_b": self.loop_b,
            "lavfi_complex": self.last_lavfi,
            "direct_aid": self.last_direct_aid,
            "latency_samples": self.last_latency_samples,
            "latency_ms": round(self.last_latency_samples * 1000.0 / max(1, self.sample_rate), 2),
            "last_ipc_ms": round(self.last_ipc_ms, 2),
            "last_error": self.last_error,
        }

    def state(self) -> dict[str, Any]:
        with self._lock:
            self._ensure_started_locked()
            return self._snapshot_locked()

    def shutdown(self) -> None:
        with self._lock:
            if self._shutdown:
                return
            self._shutdown = True
            try:
                if self._proc is not None and self._proc.poll() is None:
                    self._send_locked(["quit"], timeout=0.3)
            except Exception:
                pass
            self._close_sock_locked()
            if self._proc is not None:
                try:
                    self._proc.wait(timeout=1.5)
                except subprocess.TimeoutExpired:
                    self._proc.terminate()
                    try:
                        self._proc.wait(timeout=1.0)
                    except subprocess.TimeoutExpired:
                        self._proc.kill()
                self._proc = None
            try:
                if self._sock_path.exists():
                    self._sock_path.unlink()
            except OSError:
                pass


# ---------------------------------------------------------------------------
# 4. Single-file dark-mode studio UI + HTTP server
# ---------------------------------------------------------------------------

HTML_PAGE = r"""<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8" />
<meta name="viewport" content="width=device-width,initial-scale=1" />
<title>Fretline — mpv Target-Instrument Blend & 3-Band EQ (#147)</title>
<style>
  :root {
    --bg: #0e1014;
    --panel: #151921;
    --panel-2: #1c222d;
    --border: #283142;
    --text: #e7ecf5;
    --muted: #93a0b5;
    --accent: #5aa9ff;
    --green: #2ecc71;
    --amber: #f5a623;
    --red: #ff5c6c;
    --mono: ui-monospace, SFMono-Regular, Menlo, Monaco, Consolas, monospace;
  }
  * { box-sizing: border-box; }
  body {
    margin: 0; padding: 18px 20px 32px; background: var(--bg); color: var(--text);
    font: 14px/1.45 -apple-system, BlinkMacSystemFont, "Segoe UI", Roboto, sans-serif;
  }
  .wrap { max-width: 1120px; margin: 0 auto; display: flex; flex-direction: column; gap: 12px; }
  header { border-bottom: 1px solid var(--border); padding-bottom: 10px; }
  h1 { margin: 0 0 4px; font-size: 18px; font-weight: 650; }
  .question { margin: 0; color: var(--muted); font-size: 13px; }
  .card {
    background: var(--panel); border: 1px solid var(--border);
    border-radius: 10px; padding: 12px 14px;
  }
  .card-title {
    font-size: 11px; text-transform: uppercase; letter-spacing: .06em;
    color: var(--muted); margin: 0 0 8px; font-weight: 600;
  }
  .row { display: flex; flex-wrap: wrap; gap: 8px; align-items: center; }
  .space { justify-content: space-between; }
  button, select {
    font: inherit; color: var(--text); background: var(--panel-2);
    border: 1px solid var(--border); border-radius: 7px; padding: 6px 11px;
  }
  button { cursor: pointer; transition: border-color .1s, background .1s; }
  button:hover { border-color: var(--accent); }
  button.active { background: #1c3554; border-color: var(--accent); color: #fff; font-weight: 600; }
  button.mode.active { background: #19382c; border-color: var(--green); }
  button.primary { background: var(--accent); border-color: var(--accent); color: #09111c; font-weight: 650; }
  button.mini { padding: 2px 7px; font-size: 11.5px; border-radius: 5px; }
  select { max-width: 100%; }
  .grid-2 { display: grid; grid-template-columns: 1.15fr 1fr; gap: 12px; }
  @media (max-width: 860px) { .grid-2 { grid-template-columns: 1fr; } }
  .slider-row { display: grid; grid-template-columns: 120px 1fr 130px; gap: 10px; align-items: center; margin: 7px 0; }
  .slider-row label { font-size: 13px; font-weight: 550; }
  .slider-val { font-family: var(--mono); font-size: 12px; color: var(--muted); text-align: right; }
  input[type="range"] { width: 100%; accent-color: var(--accent); }
  .svg-box {
    background: #101319; border: 1px solid var(--border); border-radius: 8px;
    padding: 8px; margin-bottom: 6px;
  }
  svg { width: 100%; height: 150px; display: block; }
  .mono { font-family: var(--mono); font-size: 12px; }
  .state-code {
    background: #0d1016; border: 1px solid var(--border); border-radius: 7px;
    padding: 8px 10px; font-family: var(--mono); font-size: 11.5px; color: #c7d6f0;
    word-break: break-all; white-space: pre-wrap; margin-top: 6px;
  }
  .pill {
    display: inline-block; padding: 2px 8px; border-radius: 999px; font-size: 11px;
    border: 1px solid var(--border); background: var(--panel-2); color: var(--muted);
    font-family: var(--mono);
  }
  .pill.ok { color: var(--green); border-color: rgba(46,204,113,.35); }
  .pill.err { color: var(--red); border-color: rgba(255,92,108,.45); }
  .scenarios { margin: 0; padding-left: 18px; color: #cfd7e6; font-size: 13px; }
  .scenarios li { margin: 4px 0; }
  .scenarios b { color: #fff; }
  .muted { color: var(--muted); }
  .check { display: inline-flex; align-items: center; gap: 6px; font-size: 12.5px; color: var(--muted); cursor: pointer; }
  .kbd {
    font-family: var(--mono); font-size: 11px; padding: 0 5px; border-radius: 4px;
    border: 1px solid var(--border); background: #0f1218; color: var(--muted);
  }
  .seek-row { display: grid; grid-template-columns: auto 1fr auto; gap: 10px; align-items: center; }
</style>
</head>
<body>
<div class="wrap">
  <header>
    <h1>Fretline — Live <code>mpv</code> Target-Instrument Blend &amp; 3-Band EQ</h1>
    <p class="question">
      <strong>Prototype question (#147):</strong> Leveraging exact phase-coherent mixes
      (<code>No &lt;Inst&gt; + Isolated &lt;Inst&gt; == Full</code>), does live blending of
      <code>Isolated &lt;Inst&gt;</code> back into <code>No &lt;Inst&gt;</code> with a 3-band EQ
      (Lows / Mids / Highs) meaningfully improve dense practice mixes in <code>mpv</code> without
      comb-filtering or extra files on disk?
    </p>
  </header>

  <div class="card">
    <div class="row space">
      <div class="row">
        <span class="card-title" style="margin:0 4px 0 0;">Clip</span>
        <select id="clipSelect"></select>
      </div>
      <div class="row" id="instTabs"></div>
    </div>
  </div>

  <div class="card">
    <div class="row space">
      <div class="row" id="modeTabs"></div>
      <div class="muted mono" style="font-size:11.5px;">
        <span class="kbd">Space</span> Play/Pause &nbsp; <span class="kbd">1–5</span> Mode
      </div>
    </div>
    <div class="row" style="margin-top:9px;" id="presetBar"></div>
  </div>

  <div class="grid-2">
    <div class="card">
      <div class="row space" style="margin-bottom:6px;">
        <div class="card-title" style="margin:0;">3-Band EQ Response (Isolated Path)</div>
        <div class="row">
          <select id="topoSelect" title="EQ Topology">
            <option value="fir">Linear-Phase FIR (20ms)</option>
            <option value="iir">Minimum-Phase IIR (0ms)</option>
            <option value="raw">Raw Flat Blend (0ms)</option>
          </select>
          <label class="check" title="Use native single-aid playback for Full / No Inst / Isolated">
            <input type="checkbox" id="nativeBypass" /> Native aid bypass
          </label>
        </div>
      </div>
      <div class="svg-box">
        <svg id="eqSvg" viewBox="0 0 600 150" preserveAspectRatio="none"></svg>
      </div>
      <div class="slider-row">
        <label for="f1Slider">Low/Mid Xover</label>
        <input id="f1Slider" type="range" min="80" max="800" step="10" />
        <span class="slider-val" id="f1Val">250 Hz</span>
      </div>
      <div class="slider-row">
        <label for="f2Slider">Mid/High Xover</label>
        <input id="f2Slider" type="range" min="800" max="6000" step="50" />
        <span class="slider-val" id="f2Val">1800 Hz</span>
      </div>
    </div>

    <div class="card">
      <div class="card-title">Blend &amp; Band Gains</div>
      <div class="slider-row">
        <label for="blendSlider">Master Blend</label>
        <input id="blendSlider" type="range" min="0" max="100" step="1" />
        <span class="slider-val" id="blendVal">80%</span>
      </div>
      <div class="slider-row">
        <label for="lowsSlider">Lows (&lt; f1)</label>
        <input id="lowsSlider" type="range" min="0" max="150" step="1" />
        <span class="slider-val"><span id="lowsVal">0%</span></span>
      </div>
      <div class="row" style="margin:-2px 0 6px 130px;">
        <button class="mini" data-band="lows" data-val="0">0%</button>
        <button class="mini" data-band="lows" data-val="0.5">50%</button>
        <button class="mini" data-band="lows" data-val="1">100%</button>
      </div>
      <div class="slider-row">
        <label for="midsSlider">Mids (f1–f2)</label>
        <input id="midsSlider" type="range" min="0" max="150" step="1" />
        <span class="slider-val"><span id="midsVal">20%</span></span>
      </div>
      <div class="row" style="margin:-2px 0 6px 130px;">
        <button class="mini" data-band="mids" data-val="0">0%</button>
        <button class="mini" data-band="mids" data-val="0.5">50%</button>
        <button class="mini" data-band="mids" data-val="1">100%</button>
      </div>
      <div class="slider-row">
        <label for="highsSlider">Highs (&gt; f2)</label>
        <input id="highsSlider" type="range" min="0" max="150" step="1" />
        <span class="slider-val"><span id="highsVal">100%</span></span>
      </div>
      <div class="row" style="margin:-2px 0 0 130px;">
        <button class="mini" data-band="highs" data-val="0">0%</button>
        <button class="mini" data-band="highs" data-val="0.5">50%</button>
        <button class="mini" data-band="highs" data-val="1">100%</button>
      </div>
    </div>
  </div>

  <div class="card">
    <div class="card-title">Transport</div>
    <div class="seek-row">
      <button id="playBtn" class="primary" style="min-width:96px;">Play</button>
      <input id="seekSlider" type="range" min="0" max="30" step="0.05" value="0" />
      <span id="timeLabel" class="mono muted" style="min-width:110px;text-align:right;">0:00.0 / 0:00.0</span>
    </div>
    <div class="row space" style="margin-top:10px;">
      <div class="row">
        <button id="loopABtn">Set A</button>
        <button id="loopBBtn">Set B</button>
        <button id="loopClearBtn">Clear A-B</button>
        <span id="loopLabel" class="mono muted">A-B: off</span>
      </div>
      <div class="row">
        <label class="muted" for="volSlider">Vol</label>
        <input id="volSlider" type="range" min="0" max="100" step="1" style="width:90px;" />
        <span id="volVal" class="mono muted" style="min-width:34px;">70%</span>
        <label class="muted" for="speedSelect">Speed</label>
        <select id="speedSelect">
          <option value="0.5">0.50×</option>
          <option value="0.75">0.75×</option>
          <option value="0.85">0.85×</option>
          <option value="1" selected>1.00×</option>
          <option value="1.1">1.10×</option>
          <option value="1.25">1.25×</option>
        </select>
        <label class="muted" for="trSelect">Transpose</label>
        <select id="trSelect">
          <option value="-4">-4 st</option>
          <option value="-3">-3 st</option>
          <option value="-2">-2 st</option>
          <option value="-1">-1 st</option>
          <option value="0" selected>0 st</option>
          <option value="1">+1 st</option>
          <option value="2">+2 st</option>
          <option value="3">+3 st</option>
          <option value="4">+4 st</option>
        </select>
      </div>
    </div>
  </div>

  <div class="card">
    <div class="row space">
      <div class="card-title" style="margin:0;">Live <code>mpv</code> State</div>
      <div class="row">
        <span class="pill" id="latPill">latency: --</span>
        <span class="pill" id="ipcPill">ipc: --</span>
        <span class="pill ok" id="errPill">ok</span>
      </div>
    </div>
    <div id="stateSummary" class="mono muted" style="margin-top:6px;">loading...</div>
    <div id="lavfiBox" class="state-code">lavfi-complex: (none)</div>
  </div>

  <div class="card">
    <div class="card-title">Guided Listening Scenarios</div>
    <ol class="scenarios">
      <li><b>Comb-filter null check:</b> Click <i>Full Null Check (100% Flat)</i> and toggle <span class="kbd">2</span> Live Blend ↔ <span class="kbd">3</span> Full. In Linear-Phase FIR mode they should sound identical (measured -143.8 dBFS null).</li>
      <li><b>Bass pick articulation:</b> On <code>pneuma__loud_climax</code> or <code>periphery-marigold__loud</code> (Bass), click <i>Bass Pick Attack</i> and flip <span class="kbd">1</span> No Bass ↔ <span class="kbd">2</span> Live Blend. Check if high-end clank helps track timing without muddying low end.</li>
      <li><b>Guitar presence on dense walls:</b> Switch to Guitar on <code>pneuma__loud_climax</code> or <code>periphery-marigold__loud</code> and try <i>Guitar Presence</i> vs <i>Ghost Guide (25% Flat)</i>.</li>
      <li><b>FIR vs IIR ear check:</b> On <i>Bass Pick Attack</i> or <i>Sub Anchor</i>, flip EQ Topology between <i>Linear-Phase FIR (20ms)</i> and <i>Minimum-Phase IIR (0ms)</i>. Listen for phase hollowness near the crossover or clickiness on live switch.</li>
      <li><b>Stress test:</b> Try live slider drags, Speed <code>0.75×</code>, Transpose <code>-2 st</code>, and an A-B loop while in Live Blend; note whether glitches/dropouts feel acceptable for Fretline.</li>
    </ol>
  </div>
</div>

<script>
const MODES = [
  { id: "no_inst", key: "1", label: (i) => `No ${cap(i)}` },
  { id: "blend", key: "2", label: () => "Live Blend" },
  { id: "full", key: "3", label: () => "Full" },
  { id: "isolated", key: "4", label: (i) => `Isolated ${cap(i)}` },
  { id: "isolated_eq", key: "5", label: () => "EQ'd Isolated" },
];

let catalog = null;
let state = null;
let dragTimer = null;
let seeking = false;
let pendingPatch = {};

function cap(s) { return s ? s.charAt(0).toUpperCase() + s.slice(1) : ""; }
function fmtTime(sec) {
  const s = Math.max(0, Number(sec || 0));
  const m = Math.floor(s / 60);
  const r = (s - m * 60).toFixed(1).padStart(4, "0");
  return `${m}:${r}`;
}
function fmtPctDb(v) {
  const pct = Math.round(v * 100);
  if (v <= 0.001) return `${pct}% (-∞ dB)`;
  const db = 20 * Math.log10(v);
  return `${pct}% (${db >= 0 ? "+" : ""}${db.toFixed(1)} dB)`;
}

async function api(path, body) {
  const opts = body !== undefined
    ? { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify(body) }
    : {};
  const res = await fetch(path, opts);
  return await res.json();
}

function drawCurve(p) {
  const svg = document.getElementById("eqSvg");
  const W = 600, H = 150, padL = 34, padR = 10, padT = 10, padB = 20;
  const pw = W - padL - padR, ph = H - padT - padB;
  const logMin = Math.log10(20), logMax = Math.log10(20000);
  const fx = (f) => padL + ((Math.log10(f) - logMin) / (logMax - logMin)) * pw;
  const gy = (g) => padT + (1 - Math.max(0, Math.min(1.5, g)) / 1.5) * ph;

  const gridF = [50, 100, 250, 500, 1000, 2000, 5000, 10000];
  let out = "";
  for (const f of gridF) {
    const x = fx(f).toFixed(1);
    const lbl = f >= 1000 ? `${f / 1000}k` : `${f}`;
    out += `<line x1="${x}" y1="${padT}" x2="${x}" y2="${padT + ph}" stroke="#1f2736" stroke-width="1"/>`;
    out += `<text x="${x}" y="${H - 4}" fill="#6e7c94" font-size="10" text-anchor="middle" font-family="monospace">${lbl}</text>`;
  }
  for (const g of [0, 0.5, 1.0, 1.5]) {
    const y = gy(g).toFixed(1);
    out += `<line x1="${padL}" y1="${y}" x2="${W - padR}" y2="${y}" stroke="${g === 1.0 ? "#31415c" : "#1f2736"}" stroke-width="1" ${g === 1.0 ? 'stroke-dasharray="4 3"' : ""}/>`;
    out += `<text x="${padL - 5}" y="${Number(y) + 3}" fill="#6e7c94" font-size="10" text-anchor="end" font-family="monospace">${Math.round(g * 100)}%</text>`;
  }
  // Crossover markers
  for (const [f, c] of [[p.f1, "#f5a623"], [p.f2, "#f5a623"]]) {
    const x = fx(f).toFixed(1);
    out += `<line x1="${x}" y1="${padT}" x2="${x}" y2="${padT + ph}" stroke="${c}" stroke-width="1" stroke-dasharray="2 3" opacity="0.7"/>`;
  }
  const l1 = Math.log2(p.f1), l2 = Math.log2(p.f2), octW = p.oct_width || 0.5;
  const pts = [];
  const N = 140;
  for (let i = 0; i < N; i++) {
    const f = Math.pow(10, logMin + (i / (N - 1)) * (logMax - logMin));
    let amp = 1.0;
    if (p.topology !== "raw") {
      const lf = Math.log2(f);
      const u1 = Math.max(0, Math.min(1, (lf - l1) / octW + 0.5));
      const u2 = Math.max(0, Math.min(1, (lf - l2) / octW + 0.5));
      const s1 = 0.5 - 0.5 * Math.cos(Math.PI * u1);
      const s2 = 0.5 - 0.5 * Math.cos(Math.PI * u2);
      amp = p.lows * (1 - s1) + p.mids * s1 * (1 - s2) + p.highs * s2;
    }
    const eff = p.mode === "blend" ? amp * p.blend : amp;
    pts.push(`${fx(f).toFixed(1)},${gy(eff).toFixed(1)}`);
  }
  const linePts = pts.join(" ");
  const fillPts = `${fx(20).toFixed(1)},${gy(0).toFixed(1)} ${linePts} ${fx(20000).toFixed(1)},${gy(0).toFixed(1)}`;
  out += `<polygon points="${fillPts}" fill="rgba(90,169,255,0.16)"/>`;
  out += `<polyline points="${linePts}" fill="none" stroke="#5aa9ff" stroke-width="2.2"/>`;
  svg.innerHTML = out;
}

function renderCatalog() {
  const sel = document.getElementById("clipSelect");
  sel.innerHTML = "";
  for (const c of catalog.clips) {
    const opt = document.createElement("option");
    opt.value = c.id;
    opt.textContent = `${c.name} — ${c.group}`;
    sel.appendChild(opt);
  }
  const pb = document.getElementById("presetBar");
  pb.innerHTML = `<span class="muted" style="font-size:12px;margin-right:2px;">Presets:</span>`;
  for (const pr of catalog.presets) {
    const b = document.createElement("button");
    b.className = "mini";
    b.textContent = pr.label;
    b.onclick = () => sendParams({
      mode: pr.mode,
      blend: pr.blend,
      lows: pr.lows,
      mids: pr.mids,
      highs: pr.highs,
      ...(pr.f1 ? { f1: pr.f1 } : {}),
      ...(pr.f2 ? { f2: pr.f2 } : {}),
    }, true);
    pb.appendChild(b);
  }
}

function renderState(s) {
  state = s;
  const p = s.params;
  document.getElementById("clipSelect").value = s.clip_id || "";

  const it = document.getElementById("instTabs");
  it.innerHTML = "";
  for (const inst of s.available_instruments || []) {
    const b = document.createElement("button");
    b.textContent = cap(inst);
    if (inst === s.instrument) b.classList.add("active");
    b.onclick = async () => {
      const x = catalog.default_crossovers[inst];
      const wasPlaying = !state.paused;
      const next = await api("/api/load", { clip_id: state.clip_id, instrument: inst, auto_play: wasPlaying });
      if (x) {
        renderState(await api("/api/params", { f1: x[0], f2: x[1] }));
      } else {
        renderState(next);
      }
    };
    it.appendChild(b);
  }

  const mt = document.getElementById("modeTabs");
  mt.innerHTML = "";
  for (const m of MODES) {
    const b = document.createElement("button");
    b.className = "mode" + (p.mode === m.id ? " active" : "");
    b.innerHTML = `<span class="kbd">${m.key}</span> ${m.label(s.instrument)}`;
    b.onclick = () => sendParams({ mode: m.id }, true);
    mt.appendChild(b);
  }

  document.getElementById("topoSelect").value = p.topology;
  document.getElementById("nativeBypass").checked = !!p.native_bypass;
  document.getElementById("f1Slider").value = p.f1;
  document.getElementById("f1Val").textContent = `${Math.round(p.f1)} Hz`;
  document.getElementById("f2Slider").value = p.f2;
  document.getElementById("f2Val").textContent = `${Math.round(p.f2)} Hz`;

  document.getElementById("blendSlider").value = Math.round(p.blend * 100);
  document.getElementById("blendVal").textContent = `${Math.round(p.blend * 100)}%`;
  document.getElementById("lowsSlider").value = Math.round(p.lows * 100);
  document.getElementById("lowsVal").textContent = fmtPctDb(p.lows);
  document.getElementById("midsSlider").value = Math.round(p.mids * 100);
  document.getElementById("midsVal").textContent = fmtPctDb(p.mids);
  document.getElementById("highsSlider").value = Math.round(p.highs * 100);
  document.getElementById("highsVal").textContent = fmtPctDb(p.highs);

  drawCurve(p);

  const playBtn = document.getElementById("playBtn");
  playBtn.textContent = s.paused ? "Play" : "Pause";
  const seek = document.getElementById("seekSlider");
  seek.max = Math.max(1, s.duration || 1);
  if (!seeking) seek.value = s.time_pos || 0;
  document.getElementById("timeLabel").textContent = `${fmtTime(s.time_pos)} / ${fmtTime(s.duration)}`;

  const la = s.loop_a !== null && s.loop_a !== undefined ? fmtTime(s.loop_a) : "—";
  const lb = s.loop_b !== null && s.loop_b !== undefined ? fmtTime(s.loop_b) : "—";
  document.getElementById("loopLabel").textContent = (s.loop_a === null && s.loop_b === null) ? "A-B: off" : `A-B: ${la} → ${lb}`;

  document.getElementById("volSlider").value = Math.round(s.volume);
  document.getElementById("volVal").textContent = `${Math.round(s.volume)}%`;
  document.getElementById("speedSelect").value = String(Number(s.speed));
  document.getElementById("trSelect").value = String(s.transpose);

  document.getElementById("latPill").textContent = `latency: ${s.latency_ms.toFixed(1)} ms (${s.latency_samples}S)`;
  document.getElementById("ipcPill").textContent = `ipc: ${s.last_ipc_ms.toFixed(1)} ms`;
  const ep = document.getElementById("errPill");
  if (s.last_error) {
    ep.textContent = s.last_error;
    ep.className = "pill err";
  } else {
    ep.textContent = "ok";
    ep.className = "pill ok";
  }

  document.getElementById("stateSummary").textContent =
    `sr=${s.sample_rate}Hz  aid={full:${s.aids.full}, no:${s.aids.no_inst}, iso:${s.aids.isolated}}  ` +
    `mode=${p.mode}  topo=${p.topology}  direct_aid=${s.direct_aid ?? "none"}`;
  document.getElementById("lavfiBox").textContent =
    s.lavfi_complex ? s.lavfi_complex : `(native bypass → aid=${s.direct_aid})`;
}

async function sendParams(patch, immediate = false) {
  Object.assign(pendingPatch, patch);
  if (state) {
    const preview = { ...state.params, ...pendingPatch };
    drawCurve(preview);
  }
  const flush = async () => {
    const toSend = pendingPatch;
    pendingPatch = {};
    if (Object.keys(toSend).length === 0) return;
    renderState(await api("/api/params", toSend));
  };
  if (dragTimer) { clearTimeout(dragTimer); dragTimer = null; }
  if (immediate) {
    await flush();
  } else {
    dragTimer = setTimeout(flush, 75);
  }
}

async function transport(action, value) {
  renderState(await api("/api/transport", { action, value }));
}

function wireEvents() {
  document.getElementById("clipSelect").onchange = async (e) => {
    const wasPlaying = state ? !state.paused : false;
    renderState(await api("/api/load", { clip_id: e.target.value, instrument: state?.instrument || "bass", auto_play: wasPlaying }));
  };
  document.getElementById("topoSelect").onchange = (e) => sendParams({ topology: e.target.value }, true);
  document.getElementById("nativeBypass").onchange = (e) => sendParams({ native_bypass: e.target.checked }, true);

  const wireSlider = (id, key, scale = 1, fmtId = null, fmtFn = null) => {
    const el = document.getElementById(id);
    el.oninput = () => {
      const v = Number(el.value) * scale;
      if (fmtId && fmtFn) document.getElementById(fmtId).textContent = fmtFn(v);
      sendParams({ [key]: v }, false);
    };
    el.onchange = () => sendParams({ [key]: Number(el.value) * scale }, true);
  };
  wireSlider("blendSlider", "blend", 0.01, "blendVal", (v) => `${Math.round(v * 100)}%`);
  wireSlider("lowsSlider", "lows", 0.01, "lowsVal", fmtPctDb);
  wireSlider("midsSlider", "mids", 0.01, "midsVal", fmtPctDb);
  wireSlider("highsSlider", "highs", 0.01, "highsVal", fmtPctDb);
  wireSlider("f1Slider", "f1", 1, "f1Val", (v) => `${Math.round(v)} Hz`);
  wireSlider("f2Slider", "f2", 1, "f2Val", (v) => `${Math.round(v)} Hz`);

  document.querySelectorAll("button[data-band]").forEach((btn) => {
    btn.onclick = () => sendParams({ [btn.dataset.band]: Number(btn.dataset.val) }, true);
  });

  document.getElementById("playBtn").onclick = () => transport("toggle");
  const seek = document.getElementById("seekSlider");
  seek.onpointerdown = () => { seeking = true; };
  seek.onpointerup = () => { seeking = false; transport("seek", Number(seek.value)); };
  seek.onchange = () => { seeking = false; transport("seek", Number(seek.value)); };

  document.getElementById("loopABtn").onclick = () => transport("set_loop_a");
  document.getElementById("loopBBtn").onclick = () => transport("set_loop_b");
  document.getElementById("loopClearBtn").onclick = () => transport("clear_loop");

  document.getElementById("volSlider").oninput = (e) => {
    document.getElementById("volVal").textContent = `${e.target.value}%`;
  };
  document.getElementById("volSlider").onchange = (e) => transport("volume", Number(e.target.value));
  document.getElementById("speedSelect").onchange = (e) => transport("speed", Number(e.target.value));
  document.getElementById("trSelect").onchange = (e) => transport("transpose", Number(e.target.value));

  document.addEventListener("keydown", (e) => {
    if (["INPUT", "SELECT", "TEXTAREA"].includes(e.target.tagName)) return;
    if (e.code === "Space") { e.preventDefault(); transport("toggle"); return; }
    const m = MODES.find((x) => x.key === e.key);
    if (m) { e.preventDefault(); sendParams({ mode: m.id }, true); }
  });
}

async function init() {
  catalog = await api("/api/catalog");
  renderCatalog();
  wireEvents();
  renderState(await api("/api/state"));
  setInterval(async () => {
    if (seeking) return;
    try {
      const s = await api("/api/state");
      if (Object.keys(pendingPatch).length === 0) renderState(s);
    } catch (_) {}
  }, 200);
}
init();
</script>
</body>
</html>
"""


def make_handler(engine: MpvBlendEngine):
    class Handler(BaseHTTPRequestHandler):
        def log_message(self, format: str, *args: Any) -> None:  # noqa: A002
            return

        def _send_json(self, payload: Any, status: int = 200) -> None:
            raw = json.dumps(payload).encode("utf-8")
            self.send_response(status)
            self.send_header("Content-Type", "application/json; charset=utf-8")
            self.send_header("Content-Length", str(len(raw)))
            self.send_header("Cache-Control", "no-store")
            self.end_headers()
            self.wfile.write(raw)

        def _read_json(self) -> dict[str, Any]:
            length = int(self.headers.get("Content-Length") or "0")
            if length <= 0:
                return {}
            raw = self.rfile.read(length)
            return json.loads(raw.decode("utf-8"))

        def do_GET(self) -> None:  # noqa: N802
            path = urlparse(self.path).path
            if path == "/":
                raw = HTML_PAGE.encode("utf-8")
                self.send_response(HTTPStatus.OK)
                self.send_header("Content-Type", "text/html; charset=utf-8")
                self.send_header("Content-Length", str(len(raw)))
                self.send_header("Cache-Control", "no-store")
                self.end_headers()
                self.wfile.write(raw)
                return
            if path == "/api/catalog":
                self._send_json(
                    {
                        "clips": engine.catalog,
                        "default_crossovers": DEFAULT_CROSSOVERS,
                        "presets": PRESETS,
                    }
                )
                return
            if path == "/api/state":
                self._send_json(engine.state())
                return
            self._send_json({"error": "not found"}, status=404)

        def do_POST(self) -> None:  # noqa: N802
            path = urlparse(self.path).path
            try:
                body = self._read_json()
                if path == "/api/load":
                    state = engine.load(
                        str(body.get("clip_id", "")),
                        str(body.get("instrument", "bass")),
                        bool(body.get("auto_play", False)),
                    )
                    self._send_json(state)
                    return
                if path == "/api/params":
                    self._send_json(engine.apply_params(body))
                    return
                if path == "/api/transport":
                    self._send_json(
                        engine.transport(str(body.get("action", "")), body.get("value"))
                    )
                    return
                self._send_json({"error": "not found"}, status=404)
            except Exception as exc:
                self._send_json({"error": str(exc)}, status=400)

    return Handler


def main() -> int:
    parser = argparse.ArgumentParser(description="Wayfinder #147 mpv blend & 3-band EQ prototype")
    parser.add_argument("--host", default="127.0.0.1")
    parser.add_argument("--port", type=int, default=8765)
    parser.add_argument("--ao", default="pipewire", choices=("pipewire", "null", "pulse"))
    parser.add_argument("--no-open", action="store_true")
    args = parser.parse_args()

    engine = MpvBlendEngine(ao=args.ao)
    if not engine.catalog:
        print("ERROR: No benchmark or playalong clips found.", file=sys.stderr)
        return 1

    atexit.register(engine.shutdown)

    def _sig_handler(_signum: int, _frame: Any) -> None:
        engine.shutdown()
        raise SystemExit(0)

    signal.signal(signal.SIGINT, _sig_handler)
    signal.signal(signal.SIGTERM, _sig_handler)

    engine.start()
    first = engine.catalog[0]
    default_inst = "bass" if "bass" in first["instruments"] else first["instruments"][0]
    engine.load(first["id"], default_inst, auto_play=False)

    server = ThreadingHTTPServer((args.host, args.port), make_handler(engine))
    url = f"http://{args.host}:{args.port}"
    print(f"Fretline #147 mpv blend prototype running at {url} (ao={args.ao}, clips={len(engine.catalog)})", flush=True)
    if not args.no_open:
        try:
            webbrowser.open(url)
        except Exception:
            pass
    try:
        server.serve_forever()
    finally:
        server.server_close()
        engine.shutdown()
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
