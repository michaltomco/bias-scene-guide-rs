#!/usr/bin/env python3
"""PROTOTYPE (wayfinder #125): Blind Web Audio A/B audition studio server.

Self-contained stdlib HTTP server serving:
  - GET /                                    -> single-file dark-mode Web Audio A/B player
  - GET /api/round                           -> blinded clip/option metadata + saved scorecard
  - GET /api/reveal                          -> unblinded candidate IDs, labels, and full metrics
  - GET /audio/<clip_id>/<slot>/<mix>.flac   -> streams FLAC for blinded slot (no name leaks!)
  - POST /api/scorecard                      -> saves blind 1-5 scores & notes to JSON

Do NOT promote directly to production; throwaway prototype for wayfinder #125.
"""

from __future__ import annotations

import argparse
import io
import json
import mimetypes
import os
import re
import sys
import threading
from collections import OrderedDict
from http import HTTPStatus
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from typing import Any
from urllib.parse import parse_qs, urlparse

VENV_PY = Path.home() / ".local/share/bias-stems/.venv/bin/python"
try:
    import soundfile as sf
except ImportError:
    if VENV_PY.exists() and Path(sys.executable).resolve() != VENV_PY.resolve():
        os.execv(str(VENV_PY), [str(VENV_PY), __file__, *sys.argv[1:]])
    raise

BENCH_ROOT = Path.home() / ".local/share/bias-stems/benchmarks/wayfinder-124"
SHOOTOUT_ROOT = BENCH_ROOT / "shootout"
RENDERS_DIR = SHOOTOUT_ROOT / "renders"
REPORTS_DIR = SHOOTOUT_ROOT / "reports"

HTML_PAGE = r"""<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8" />
<meta name="viewport" content="width=device-width,initial-scale=1" />
<title>Fretline — Blind A/B Separation Audition (#125)</title>
<style>
  :root {
    --bg: #0f1115;
    --panel: #161a22;
    --panel-2: #1d232e;
    --border: #2a3242;
    --text: #e6ebf5;
    --muted: #929eb3;
    --accent: #5aa9ff;
    --accent-2: #2ecc71;
    --warn: #f5a623;
    --bad: #ff5c6c;
    --mono: ui-monospace, SFMono-Regular, Menlo, Monaco, Consolas, monospace;
  }
  * { box-sizing: border-box; }
  body {
    margin: 0; padding: 20px; background: var(--bg); color: var(--text);
    font: 14px/1.45 -apple-system, BlinkMacSystemFont, "Segoe UI", Roboto, sans-serif;
  }
  .wrap { max-width: 1180px; margin: 0 auto; display: flex; flex-direction: column; gap: 14px; }
  header {
    display: flex; justify-content: space-between; align-items: center; gap: 12px;
    border-bottom: 1px solid var(--border); padding-bottom: 12px;
  }
  h1 { margin: 0; font-size: 18px; font-weight: 600; }
  .sub { color: var(--muted); font-size: 12px; }
  .pill {
    display: inline-block; padding: 2px 8px; border-radius: 999px; font-size: 11px;
    border: 1px solid var(--border); background: var(--panel-2); color: var(--muted);
  }
  .pill.pass { color: var(--accent-2); border-color: rgba(46,204,113,.35); }
  .pill.fail { color: var(--bad); border-color: rgba(255,92,108,.4); }
  .card {
    background: var(--panel); border: 1px solid var(--border); border-radius: 10px; padding: 14px 16px;
  }
  .row { display: flex; flex-wrap: wrap; gap: 10px; align-items: center; }
  .space { justify-content: space-between; }
  button, select, input[type="text"], textarea {
    font: inherit; color: var(--text); background: var(--panel-2);
    border: 1px solid var(--border); border-radius: 7px; padding: 6px 11px;
  }
  button { cursor: pointer; transition: border-color .1s, background .1s; }
  button:hover { border-color: var(--accent); }
  button.active { background: #1e3554; border-color: var(--accent); color: #fff; font-weight: 600; }
  button.mode.active { background: #1c3a2d; border-color: var(--accent-2); }
  button.primary { background: var(--accent); border-color: var(--accent); color: #09111c; font-weight: 600; }
  button.danger { border-color: rgba(255,92,108,.5); color: #ff9aa3; }
  .opts { display: grid; grid-template-columns: repeat(auto-fill, minmax(120px, 1fr)); gap: 8px; margin-top: 8px; }
  .opt-btn { text-align: left; padding: 9px 10px; display: flex; flex-direction: column; gap: 2px; }
  .opt-btn .k { font-family: var(--mono); font-size: 11px; color: var(--muted); }
  .opt-btn .name { font-weight: 600; font-size: 13px; }
  .opt-btn .sub2 { font-size: 11px; color: var(--muted); }
  .seek-wrap { display: flex; align-items: center; gap: 10px; margin-top: 10px; }
  input[type="range"] { accent-color: var(--accent); }
  #seek { flex: 1; }
  .time { font-family: var(--mono); font-size: 12px; color: var(--muted); min-width: 110px; text-align: right; }
  .shortcuts { font-family: var(--mono); font-size: 11px; color: var(--muted); margin-top: 8px; }
  table { width: 100%; border-collapse: collapse; font-size: 12.5px; }
  th, td { padding: 7px 8px; border-bottom: 1px solid var(--border); text-align: left; vertical-align: middle; }
  th { color: var(--muted); font-weight: 600; font-size: 11.5px; }
  .score-sel { width: 54px; padding: 4px 6px; font-family: var(--mono); }
  .score-cards { display: flex; flex-direction: column; gap: 10px; }
  .sc-card {
    background: var(--panel-2); border: 1px solid var(--border); border-radius: 9px; padding: 10px 12px;
    display: flex; flex-direction: column; gap: 8px;
  }
  .sc-card.active { border-color: var(--accent); background: #192434; }
  .sc-head { display: flex; flex-wrap: wrap; justify-content: space-between; align-items: center; gap: 8px; }
  .sc-ratings { display: grid; grid-template-columns: repeat(auto-fit, minmax(195px, 1fr)); gap: 10px 14px; }
  .rate-group { display: flex; flex-direction: column; align-items: flex-start; gap: 5px; font-size: 12px; min-width: 0; }
  .rate-lbl { color: var(--muted); white-space: normal; line-height: 1.25; }
  .rate-btns { display: flex; gap: 5px; }
  .rate-btn {
    width: 32px; height: 28px; padding: 0; font-family: var(--mono); font-size: 12px;
    border-radius: 5px; border: 1px solid var(--border); background: #121720; color: var(--muted);
  }
  .rate-btn:hover { border-color: var(--accent); color: var(--text); }
  .rate-btn.selected { background: var(--accent); border-color: var(--accent); color: #09111c; font-weight: 700; }
  .rate-btn.selected.overall { background: var(--accent-2); border-color: var(--accent-2); color: #07190e; }
  .sc-notes { display: grid; grid-template-columns: repeat(auto-fit, minmax(240px, 1fr)); gap: 8px; }
  .note-col { display: flex; flex-direction: column; gap: 3px; }
  .note-col label { font-size: 11px; color: var(--muted); }
  .notes-in { width: 100%; min-width: 140px; padding: 5px 8px; font-size: 12px; background: #121720; }
  .jump-mini { padding: 3px 8px; font-size: 11.5px; }
  .mono { font-family: var(--mono); }
  .muted { color: var(--muted); }
  .status { font-size: 12px; color: var(--accent); }
  .reveal-box { margin-top: 10px; padding: 10px 12px; border-radius: 8px; background: #121720; border: 1px solid var(--border); }
  .hidden { display: none; }
</style>
</head>
<body>
<div class="wrap">
  <header>
    <div>
      <h1 id="roundTitle">Blind A/B Separation Audition</h1>
      <div class="sub">Wayfinder #125 prototype · Per-clip randomized blind slots · Sample-accurate instant switching</div>
    </div>
    <div class="row">
      <select id="roundSel" title="Select audition round"></select>
      <span id="ctxBadge" class="pill">ctx: init</span>
      <span id="loadStatus" class="status">Initializing…</span>
      <button id="testToneBtn">Test Tone</button>
      <button id="revealBtn" class="danger">Reveal Blind Key</button>
    </div>
  </header>

  <div class="card">
    <div class="row space">
      <div class="row">
        <label class="muted">Clip</label>
        <select id="clipSel"></select>
        <label class="muted" style="margin-left:8px;">Instrument</label>
        <select id="instSel"></select>
      </div>
      <div class="row">
        <button id="mFull" class="mode" data-mode="full">Full [F]</button>
        <button id="mIso" class="mode active" data-mode="iso">Isolated [I]</button>
        <button id="mNo" class="mode" data-mode="no">No Instrument [N]</button>
      </div>
    </div>

    <div class="seek-wrap">
      <button id="playBtn" class="primary" style="min-width:86px;">Play [Space]</button>
      <input id="seek" type="range" min="0" max="1" step="0.01" value="0" />
      <span class="time" id="timeLbl">0:00.0 / 0:00.0</span>
      <div title="Live output meter" style="width:72px;height:10px;background:#0d1016;border:1px solid var(--border);border-radius:5px;overflow:hidden;">
        <div id="meterBar" style="height:100%;width:0%;background:var(--accent-2);transition:width .04s linear;"></div>
      </div>
      <label class="muted" style="font-size:11px;">Vol</label>
      <input id="vol" type="range" min="0" max="1.2" step="0.02" value="0.9" style="width:88px;" />
    </div>

    <div class="row" style="margin-top:8px;">
      <button id="loopStartBtn">Set A [[]</button>
      <button id="loopEndBtn">Set B []]</button>
      <button id="loopToggleBtn">Loop: OFF [L]</button>
      <button id="loopClearBtn">Clear [R]</button>
      <span class="muted mono" id="loopLbl" style="font-size:11.5px;">A=— B=—</span>
    </div>

    <div style="margin-top:10px;">
      <div class="muted" style="font-size:11.5px;">Blind Options (instant switch preserves playback position, 5 ms click-free ramp)</div>
      <div id="optsGrid" class="opts"></div>
    </div>
    <div class="shortcuts">
      Keys: Space Play/Pause · 1–9 Switch Option · F Full · I Isolated · N No Inst · B/G/V/D Bass/Guitar/Vocals/Drums · ←/→ Seek ±2s · [ / ] Set Loop A/B · L Toggle Loop · R Clear Loop
    </div>
  </div>

  <div class="card">
    <div class="row space" style="margin-bottom:8px;">
      <div>
        <strong>Blind Ear-Test Scorecard (1–5)</strong>
        <span class="muted" style="margin-left:8px;font-size:12px;">Click 1–5 (click again to clear) · Notes auto-saved to <span class="mono" id="scorePath">scorecard.json</span></span>
      </div>
      <div class="row">
        <span id="saveStatus" class="status"></span>
        <button id="saveBtn" class="primary">Save Scorecard</button>
      </div>
    </div>
    <div id="scoreCards" class="score-cards"></div>
    <div style="margin-top:10px;">
      <label class="muted" style="font-size:12px;">Clip Overall Notes / Pick</label>
      <input id="clipNotes" type="text" class="notes-in" placeholder="e.g. Best SOTA pair, best single Fast candidate, artifacts heard..." style="margin-top:4px;" />
    </div>
    <div id="revealBox" class="reveal-box hidden"></div>
  </div>
</div>

<script>
const state = {
  round: null,
  clipId: null,
  inst: null,
  mode: 'iso', // 'full' | 'iso' | 'no'
  slot: null,
  revealed: false,
  revealData: null,
  scorecard: { clips: {} },
  // Web Audio
  ctx: null,
  masterGain: null,
  analyser: null,
  meterBuf: null,
  buffers: new Map(), // key: `${clipId}|${slot}|${mixName}` -> AudioBuffer
  duration: 0,
  playing: false,
  playStartCtx: 0,
  playOffset: 0,
  activeSource: null,
  activeGain: null,
  loopOn: false,
  loopA: null,
  loopB: null,
  rafId: null,
  autoSaveTimer: null,
};

function fmtTime(s) {
  s = Math.max(0, Number(s) || 0);
  const m = Math.floor(s / 60);
  const rem = s - m * 60;
  return `${m}:${rem < 10 ? '0' : ''}${rem.toFixed(1)}`;
}

function mixNameFor(inst, mode) {
  if (mode === 'full') return 'full';
  if (mode === 'iso') return inst;
  return `no_${inst}`;
}

function updateCtxBadge() {
  const el = document.getElementById('ctxBadge');
  if (!el) return;
  const st = state.ctx ? state.ctx.state : 'uninit';
  el.textContent = `ctx: ${st}`;
  el.className = 'pill ' + (st === 'running' ? 'pass' : 'fail');
}

async function ensureCtx(forPlayback = false) {
  if (!state.ctx) {
    state.ctx = new (window.AudioContext || window.webkitAudioContext)();
    state.masterGain = state.ctx.createGain();
    state.masterGain.gain.value = Number(document.getElementById('vol').value);
    state.analyser = state.ctx.createAnalyser();
    state.analyser.fftSize = 256;
    state.meterBuf = new Uint8Array(state.analyser.frequencyBinCount);
    state.masterGain.connect(state.analyser);
    state.analyser.connect(state.ctx.destination);
    state.ctx.onstatechange = updateCtxBadge;
  }
  if (forPlayback && state.ctx.state !== 'running') {
    await state.ctx.resume();
  }
  updateCtxBadge();
}

async function playTestTone() {
  await ensureCtx(true);
  const now = state.ctx.currentTime;
  const osc = state.ctx.createOscillator();
  const g = state.ctx.createGain();
  osc.type = 'sine';
  osc.frequency.setValueAtTime(440, now);
  g.gain.setValueAtTime(0.0, now);
  g.gain.linearRampToValueAtTime(0.125, now + 0.01);
  g.gain.linearRampToValueAtTime(0.0, now + 0.30);
  osc.connect(g);
  g.connect(state.masterGain);
  osc.start(now);
  osc.stop(now + 0.32);
}

function currentOffset() {
  if (!state.playing || !state.ctx) return state.playOffset;
  let pos = state.playOffset + (state.ctx.currentTime - state.playStartCtx);
  if (state.loopOn && state.loopA !== null && state.loopB !== null && state.loopB > state.loopA) {
    const span = state.loopB - state.loopA;
    if (pos >= state.loopB) {
      pos = state.loopA + ((pos - state.loopA) % span);
    }
  }
  if (state.duration > 0 && pos >= state.duration) {
    return state.duration;
  }
  return Math.max(0, pos);
}

function stopCurrentSource(fade = true) {
  if (!state.activeSource) return;
  const src = state.activeSource;
  const g = state.activeGain;
  state.activeSource = null;
  state.activeGain = null;
  try {
    if (fade && state.ctx && g) {
      const now = state.ctx.currentTime;
      g.gain.cancelScheduledValues(now);
      g.gain.setValueAtTime(g.gain.value, now);
      g.gain.linearRampToValueAtTime(0.0, now + 0.005);
      src.stop(now + 0.008);
    } else {
      src.stop();
    }
  } catch (_) {}
}

async function startActiveBuffer(offsetSec) {
  await ensureCtx(true);
  const mix = mixNameFor(state.inst, state.mode);
  const key = `${state.round.round_id}|${state.clipId}|${state.slot}|${mix}`;
  const buf = state.buffers.get(key);
  if (!buf) {
    document.getElementById('loadStatus').textContent = `Buffer not ready: ${state.slot} (${mix})`;
    return;
  }
  stopCurrentSource(true);
  const now = state.ctx.currentTime;
  const src = state.ctx.createBufferSource();
  src.buffer = buf;
  const g = state.ctx.createGain();
  g.gain.setValueAtTime(0.0, now);
  g.gain.linearRampToValueAtTime(1.0, now + 0.005);
  src.connect(g);
  g.connect(state.masterGain);

  if (state.loopOn && state.loopA !== null && state.loopB !== null && state.loopB > state.loopA) {
    src.loop = true;
    src.loopStart = Math.max(0, Math.min(state.loopA, buf.duration));
    src.loopEnd = Math.max(src.loopStart + 0.05, Math.min(state.loopB, buf.duration));
  }
  const safeOffset = Math.max(0, Math.min(offsetSec, Math.max(0, buf.duration - 0.01)));
  src.start(now, safeOffset);
  state.activeSource = src;
  state.activeGain = g;
  state.playOffset = safeOffset;
  state.playStartCtx = now;
  state.playing = true;
  state.duration = buf.duration;
  document.getElementById('playBtn').textContent = 'Pause [Space]';
}

function pausePlayback() {
  state.playOffset = currentOffset();
  state.playing = false;
  stopCurrentSource(true);
  document.getElementById('playBtn').textContent = 'Play [Space]';
}

async function togglePlay() {
  if (state.playing) pausePlayback();
  else await startActiveBuffer(state.playOffset >= state.duration - 0.05 ? 0 : state.playOffset);
}

function switchTarget({ slot = state.slot, mode = state.mode } = {}) {
  const pos = currentOffset();
  state.slot = slot;
  state.mode = mode;
  renderOptionButtons();
  renderModeButtons();
  if (state.playing) {
    void startActiveBuffer(pos);
  }
}

function seekTo(sec) {
  const clamped = Math.max(0, Math.min(sec, state.duration || 0));
  state.playOffset = clamped;
  if (state.playing) {
    void startActiveBuffer(clamped);
  }
  updateTimeUI();
}

function updateLoopUI() {
  const a = state.loopA === null ? '—' : fmtTime(state.loopA);
  const b = state.loopB === null ? '—' : fmtTime(state.loopB);
  document.getElementById('loopLbl').textContent = `A=${a} B=${b}`;
  const btn = document.getElementById('loopToggleBtn');
  btn.textContent = `Loop: ${state.loopOn ? 'ON' : 'OFF'} [L]`;
  btn.classList.toggle('active', state.loopOn);
}

function updateTimeUI() {
  const pos = currentOffset();
  document.getElementById('timeLbl').textContent = `${fmtTime(pos)} / ${fmtTime(state.duration)}`;
  const seek = document.getElementById('seek');
  if (state.duration > 0) {
    seek.max = state.duration.toFixed(2);
    seek.value = Math.min(pos, state.duration).toFixed(2);
  }
  if (state.playing && state.duration > 0 && !state.loopOn && pos >= state.duration - 0.01) {
    pausePlayback();
    state.playOffset = 0;
  }
}

function tick() {
  updateTimeUI();
  const bar = document.getElementById('meterBar');
  if (bar && state.analyser && state.meterBuf) {
    state.analyser.getByteTimeDomainData(state.meterBuf);
    let peak = 0;
    for (let i = 0; i < state.meterBuf.length; i++) {
      const v = Math.abs((state.meterBuf[i] - 128) / 128);
      if (v > peak) peak = v;
    }
    bar.style.width = `${Math.min(100, Math.round(peak * 140))}%`;
  }
  state.rafId = requestAnimationFrame(tick);
}

async function preloadClip(clipId, inst) {
  await ensureCtx(false);
  const roundId = state.round.round_id;
  const slots = state.round.option_slots;
  const mixes = ['full', inst, `no_${inst}`];
  const jobs = [];
  for (const slot of slots) {
    for (const mix of mixes) {
      jobs.push({ slot, mix });
    }
  }
  let loaded = 0;
  let errors = 0;
  const total = jobs.length;
  const status = document.getElementById('loadStatus');
  status.textContent = `Loading 0/${total} WAV buffers…`;

  let nextIdx = 0;
  const concurrency = 4;
  async function worker() {
    while (nextIdx < jobs.length) {
      const { slot, mix } = jobs[nextIdx++];
      const key = `${roundId}|${clipId}|${slot}|${mix}`;
      if (state.buffers.has(key)) {
        loaded++;
        status.textContent = `Loading ${loaded}/${total} WAV buffers…`;
        continue;
      }
      try {
        const res = await fetch(`/audio/${encodeURIComponent(roundId)}/${encodeURIComponent(clipId)}/${encodeURIComponent(slot)}/${encodeURIComponent(mix)}.wav`);
        if (!res.ok) throw new Error(`HTTP ${res.status}`);
        const ab = await res.arrayBuffer();
        const buf = await state.ctx.decodeAudioData(ab);
        state.buffers.set(key, buf);
        if (state.duration === 0 && buf.duration > 0) state.duration = buf.duration;
        loaded++;
        status.textContent = loaded + errors === total
          ? (errors ? `Ready with ${errors} error(s)` : `Ready (${total} buffers decoded)`)
          : `Loading ${loaded}/${total} WAV buffers…`;
      } catch (err) {
        errors++;
        console.error('load error', key, err);
        status.textContent = `Error loading ${slot}/${mix}: ${err.message || err}`;
      }
    }
  }

  const workers = [];
  for (let i = 0; i < concurrency; i++) workers.push(worker());
  await Promise.all(workers);
  if (state.buffers.has(`${roundId}|${clipId}|${state.slot}|full`)) {
    state.duration = state.buffers.get(`${roundId}|${clipId}|${state.slot}|full`).duration;
  }
  updateTimeUI();
}

function instLabels(inst) {
  const cap = inst ? (inst[0].toUpperCase() + inst.slice(1)) : 'Instrument';
  if (inst === 'vocals') {
    return { iso: 'Isolated Vocals', no: 'No Vocals (Instrumental)' };
  }
  return { iso: `Isolated ${cap}`, no: `No ${cap}` };
}

function getClipScore(clipId) {
  if (!state.scorecard.clips[clipId]) {
    state.scorecard.clips[clipId] = { by_instrument: {}, notes: '' };
  }
  const c = state.scorecard.clips[clipId];
  if (!c.by_instrument) c.by_instrument = {};
  return c;
}

function getSlotScore(clipId, inst, slot) {
  const c = getClipScore(clipId);
  if (!c.by_instrument[inst]) c.by_instrument[inst] = {};
  const map = c.by_instrument[inst];
  if (!map[slot]) {
    const legacy = c.options && c.options[slot] ? c.options[slot] : {};
    map[slot] = {
      overall: legacy.overall ?? null,
      iso_rating: legacy.iso_rating ?? legacy.bleedless ?? null,
      no_rating: legacy.no_rating ?? legacy.fullness ?? null,
      clarity: legacy.clarity ?? null,
      iso_notes: legacy.iso_notes ?? '',
      no_notes: legacy.no_notes ?? '',
      notes: legacy.notes ?? '',
    };
  }
  return map[slot];
}

function scheduleAutoSave() {
  const status = document.getElementById('saveStatus');
  if (status) status.textContent = 'Unsaved…';
  if (state.autoSaveTimer) clearTimeout(state.autoSaveTimer);
  state.autoSaveTimer = setTimeout(() => {
    state.autoSaveTimer = null;
    void saveScorecard(true);
  }, 600);
}

function renderModeButtons() {
  document.querySelectorAll('button.mode').forEach(b => {
    b.classList.toggle('active', b.dataset.mode === state.mode);
  });
}

function renderOptionButtons() {
  const grid = document.getElementById('optsGrid');
  grid.innerHTML = '';
  state.round.option_slots.forEach((slot, idx) => {
    const btn = document.createElement('button');
    btn.className = 'opt-btn' + (slot === state.slot ? ' active' : '');
    const revInfo = state.revealed && state.revealData
      ? state.revealData.per_clip_slot_info[state.clipId]?.[slot]
      : null;
    const tag = revInfo ? (revInfo.gates_ok ? 'PASS' : 'RAW/FAIL') : 'BLIND';
    btn.innerHTML = `
      <span class="k">[${idx + 1}] ${tag}</span>
      <span class="name">Option ${idx + 1}</span>
      <span class="sub2">${revInfo ? revInfo.candidate_id : 'Blind slot'}</span>
    `;
    btn.onclick = () => switchTarget({ slot });
    grid.appendChild(btn);
  });
  document.querySelectorAll('.sc-card').forEach(el => {
    el.classList.toggle('active', el.dataset.slot === state.slot);
  });
}

function makeRatingGroup(label, currentVal, isOverall, onSelect) {
  const wrap = document.createElement('div');
  wrap.className = 'rate-group';
  const lbl = document.createElement('span');
  lbl.className = 'rate-lbl';
  lbl.textContent = label;
  const btns = document.createElement('div');
  btns.className = 'rate-btns';
  [1, 2, 3, 4, 5].forEach(n => {
    const b = document.createElement('button');
    b.type = 'button';
    b.className = 'rate-btn' + (currentVal === n ? (' selected' + (isOverall ? ' overall' : '')) : '');
    b.textContent = String(n);
    b.onclick = () => {
      const next = (currentVal === n) ? null : n;
      onSelect(next);
      currentVal = next;
      btns.querySelectorAll('.rate-btn').forEach((other, i) => {
        other.className = 'rate-btn' + (next === i + 1 ? (' selected' + (isOverall ? ' overall' : '')) : '');
      });
      scheduleAutoSave();
    };
    btns.appendChild(b);
  });
  wrap.append(lbl, btns);
  return wrap;
}

function makeNoteField(label, placeholder, value, onInput) {
  const col = document.createElement('div');
  col.className = 'note-col';
  const lbl = document.createElement('label');
  lbl.textContent = label;
  const inp = document.createElement('input');
  inp.type = 'text';
  inp.className = 'notes-in';
  inp.value = value || '';
  inp.placeholder = placeholder;
  inp.oninput = () => {
    onInput(inp.value);
    scheduleAutoSave();
  };
  col.append(lbl, inp);
  return col;
}

function renderScorecard() {
  const container = document.getElementById('scoreCards');
  container.innerHTML = '';
  const clipScore = getClipScore(state.clipId);
  const clipMeta = state.round.clip_options[state.clipId] || {};
  const lbls = instLabels(state.inst);

  state.round.option_slots.forEach((slot, idx) => {
    const sc = getSlotScore(state.clipId, state.inst, slot);
    const info = clipMeta[slot] || {};
    const card = document.createElement('div');
    card.className = 'sc-card' + (slot === state.slot ? ' active' : '');
    card.dataset.slot = slot;

    const head = document.createElement('div');
    head.className = 'sc-head';
    const left = document.createElement('div');
    left.className = 'row';
    const optBtn = document.createElement('button');
    optBtn.textContent = `Option ${idx + 1} [${idx + 1}]`;
    optBtn.className = 'jump-mini';
    optBtn.onclick = () => switchTarget({ slot });
    const rinfo = state.revealed && state.revealData
      ? state.revealData.per_clip_slot_info[state.clipId]?.[slot]
      : null;
    const pill = document.createElement('span');
    if (rinfo) {
      pill.className = 'pill ' + (rinfo.gates_ok ? 'pass' : 'fail');
      pill.textContent = rinfo.gates_ok ? 'PASS' : (rinfo.is_asymmetric_probe ? 'ASYM' : (rinfo.is_raw_control ? 'RAW' : 'FAIL'));
    } else {
      pill.className = 'pill';
      pill.textContent = 'Blind';
    }
    left.append(optBtn, pill);

    if (rinfo) {
      const revSpan = document.createElement('span');
      revSpan.className = 'mono muted';
      revSpan.style.fontSize = '11.5px';
      const r4 = rinfo.res4_rel_db !== null && rinfo.res4_rel_db !== undefined ? ` res4=${rinfo.res4_rel_db} dB` : '';
      revSpan.textContent = `${rinfo.candidate_id} — ${rinfo.label} (tp=${rinfo.max_tp} dBTP, recon=${rinfo.max_recon} dB${r4})`;
      left.appendChild(revSpan);
    }

    const right = document.createElement('div');
    right.className = 'row';
    const jFull = document.createElement('button');
    jFull.className = 'jump-mini';
    jFull.textContent = 'Play Full';
    jFull.onclick = () => switchTarget({ slot, mode: 'full' });
    const jIso = document.createElement('button');
    jIso.className = 'jump-mini';
    jIso.textContent = `Play ${lbls.iso}`;
    jIso.onclick = () => switchTarget({ slot, mode: 'iso' });
    const jNo = document.createElement('button');
    jNo.className = 'jump-mini';
    jNo.textContent = `Play ${lbls.no}`;
    jNo.onclick = () => switchTarget({ slot, mode: 'no' });
    right.append(jFull, jIso, jNo);
    head.append(left, right);

    const ratings = document.createElement('div');
    ratings.className = 'sc-ratings';
    ratings.append(
      makeRatingGroup('Overall (1–5)', sc.overall, true, v => sc.overall = v),
      makeRatingGroup(`${lbls.iso} (1–5)`, sc.iso_rating, false, v => { sc.iso_rating = v; sc.bleedless = v; }),
      makeRatingGroup(`${lbls.no} (1–5)`, sc.no_rating, false, v => { sc.no_rating = v; sc.fullness = v; }),
      makeRatingGroup('Clarity (1–5)', sc.clarity, false, v => sc.clarity = v),
    );

    const notes = document.createElement('div');
    notes.className = 'sc-notes';
    notes.append(
      makeNoteField(`${lbls.iso} note`, `bleed, artifacts, sharpness on ${lbls.iso.toLowerCase()}…`, sc.iso_notes, v => sc.iso_notes = v),
      makeNoteField(`${lbls.no} note`, `ghosting, pumping, guitar/cymbal tone on ${lbls.no.toLowerCase()}…`, sc.no_notes, v => sc.no_notes = v),
      makeNoteField('Overall note', 'general verdict / comparison vs others…', sc.notes, v => sc.notes = v),
    );

    card.append(head, ratings, notes);
    container.appendChild(card);
  });

  const cn = document.getElementById('clipNotes');
  cn.value = clipScore.notes || '';
  cn.oninput = () => {
    clipScore.notes = cn.value;
    scheduleAutoSave();
  };
}

function avgOverallForCandidate(candidateId, onlyInst = null) {
  if (!state.revealData) return '—';
  const vals = [];
  for (const clipId of state.round.clips.map(c => c.clip_id)) {
    const slotMap = state.revealData.per_clip_slot_info[clipId] || {};
    for (const [slot, info] of Object.entries(slotMap)) {
      if (info.candidate_id === candidateId) {
        const c = state.scorecard.clips[clipId];
        const insts = onlyInst ? [onlyInst] : state.round.instruments;
        for (const inst of insts) {
          const sc = c?.by_instrument?.[inst]?.[slot] || (inst === state.inst ? c?.options?.[slot] : null);
          if (sc && typeof sc.overall === 'number') vals.push(sc.overall);
        }
      }
    }
  }
  if (!vals.length) return '—';
  return (vals.reduce((a, b) => a + b, 0) / vals.length).toFixed(2);
}

async function saveScorecard(isAuto = false) {
  if (state.autoSaveTimer) {
    clearTimeout(state.autoSaveTimer);
    state.autoSaveTimer = null;
  }
  const status = document.getElementById('saveStatus');
  status.textContent = isAuto ? 'Auto-saving…' : 'Saving…';
  try {
    const res = await fetch(`/api/scorecard?round=${encodeURIComponent(state.round.round_id)}`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify(state.scorecard),
    });
    const out = await res.json();
    status.textContent = out.ok
      ? `${isAuto ? 'Auto-saved' : 'Saved'} ${new Date().toLocaleTimeString()}`
      : 'Save failed';
  } catch (e) {
    status.textContent = 'Save error';
  }
}

async function revealKey() {
  if (!state.revealData) {
    const res = await fetch(`/api/reveal?round=${encodeURIComponent(state.round.round_id)}`);
    state.revealData = await res.json();
  }
  state.revealed = !state.revealed;
  document.getElementById('revealBtn').textContent = state.revealed ? 'Hide Blind Key' : 'Reveal Blind Key';
  renderOptionButtons();
  renderScorecard();
  const box = document.getElementById('revealBox');
  if (state.revealed) {
    box.classList.remove('hidden');
    const rows = state.revealData.summary_rows.map(r =>
      `<tr>
        <td class="mono">${r.candidate_id}</td>
        <td>${r.label}</td>
        <td class="mono"><strong>${avgOverallForCandidate(r.candidate_id, null)}</strong></td>
        <td class="mono">${avgOverallForCandidate(r.candidate_id, state.inst)}</td>
        <td><span class="pill ${r.gates_ok ? 'pass' : 'fail'}">${r.gates_ok ? 'PASS' : (r.is_asymmetric_probe ? 'ASYM' : (r.is_raw_control ? 'RAW' : 'FAIL'))}</span></td>
        <td class="mono">${r.max_tp} dBTP</td>
        <td class="mono">${r.max_recon} dB</td>
        <td class="mono">${r.avg_res4_rel !== null ? r.avg_res4_rel + ' dB' : '—'}</td>
        <td class="mono">${r.max_vram} GB</td>
        <td class="mono">${r.med_6min} min</td>
      </tr>`
    ).join('');
    box.innerHTML = `<div style="margin-bottom:6px;"><strong>Unblinded Summary (${state.round.round_id})</strong></div>
      <table><thead><tr><th>ID</th><th>Candidate</th><th>Avg All</th><th>Avg ${state.inst}</th><th>Gates</th><th>Max TP</th><th>Max Recon</th><th>Avg res4</th><th>Max VRAM</th><th>Med 6m</th></tr></thead>
      <tbody>${rows}</tbody></table>`;
  } else {
    box.classList.add('hidden');
  }
}

async function selectClip(clipId) {
  if (state.playing) pausePlayback();
  state.buffers.clear();
  state.clipId = clipId;
  state.playOffset = 0;
  state.duration = 0;
  renderOptionButtons();
  renderScorecard();
  await preloadClip(state.clipId, state.inst);
}

async function selectInstrument(inst) {
  if (!state.round.instruments.includes(inst)) return;
  const pos = currentOffset();
  const wasPlaying = state.playing;
  if (wasPlaying) pausePlayback();
  state.buffers.clear();
  state.inst = inst;
  document.getElementById('instSel').value = inst;
  renderScorecard();
  await preloadClip(state.clipId, state.inst);
  if (wasPlaying) void startActiveBuffer(pos);
}

async function loadRound(roundId = null) {
  if (state.playing) pausePlayback();
  state.buffers.clear();
  state.revealed = false;
  state.revealData = null;
  document.getElementById('revealBtn').textContent = 'Reveal Blind Key';
  document.getElementById('revealBox').classList.add('hidden');

  const url = roundId ? `/api/round?round=${encodeURIComponent(roundId)}` : '/api/round';
  const res = await fetch(url);
  state.round = await res.json();
  document.getElementById('roundTitle').textContent = state.round.title;
  document.getElementById('scorePath').textContent = state.round.scorecard_filename;
  state.scorecard = state.round.scorecard || { round_id: state.round.round_id, clips: {} };

  const clipSel = document.getElementById('clipSel');
  clipSel.innerHTML = '';
  state.round.clips.forEach(c => {
    const o = document.createElement('option');
    o.value = c.clip_id;
    o.textContent = `${c.title} — ${c.clip_id} (${c.duration_s}s)`;
    clipSel.appendChild(o);
  });
  const instSel = document.getElementById('instSel');
  instSel.innerHTML = '';
  state.round.instruments.forEach(inst => {
    const o = document.createElement('option');
    o.value = inst;
    o.textContent = inst[0].toUpperCase() + inst.slice(1);
    instSel.appendChild(o);
  });

  state.clipId = state.round.clips[0].clip_id;
  state.inst = state.round.instruments[0];
  state.slot = state.round.option_slots[0];
  state.playOffset = 0;
  state.duration = 0;
  renderOptionButtons();
  renderModeButtons();
  renderScorecard();
  updateLoopUI();
  await preloadClip(state.clipId, state.inst);
}

async function init() {
  const roundsRes = await fetch('/api/rounds');
  const roundsInfo = await roundsRes.json();
  const roundSel = document.getElementById('roundSel');
  roundSel.innerHTML = '';
  roundsInfo.rounds.forEach(r => {
    const o = document.createElement('option');
    o.value = r.round_id;
    o.textContent = r.title;
    if (r.round_id === roundsInfo.default_round) o.selected = true;
    roundSel.appendChild(o);
  });
  roundSel.onchange = () => { void loadRound(roundSel.value); };

  const clipSel = document.getElementById('clipSel');
  const instSel = document.getElementById('instSel');
  clipSel.onchange = () => { void selectClip(clipSel.value); };
  instSel.onchange = () => { void selectInstrument(instSel.value); };

  document.querySelectorAll('button.mode').forEach(b => {
    b.onclick = () => switchTarget({ mode: b.dataset.mode });
  });
  document.getElementById('playBtn').onclick = togglePlay;
  document.getElementById('seek').oninput = e => seekTo(Number(e.target.value));
  document.getElementById('vol').oninput = e => {
    if (state.masterGain) state.masterGain.gain.value = Number(e.target.value);
  };
  document.getElementById('loopStartBtn').onclick = () => { state.loopA = currentOffset(); updateLoopUI(); };
  document.getElementById('loopEndBtn').onclick = () => { state.loopB = currentOffset(); updateLoopUI(); };
  document.getElementById('loopToggleBtn').onclick = () => {
    state.loopOn = !state.loopOn;
    updateLoopUI();
    if (state.playing) void startActiveBuffer(currentOffset());
  };
  document.getElementById('loopClearBtn').onclick = () => {
    state.loopOn = false; state.loopA = null; state.loopB = null; updateLoopUI();
    if (state.playing) void startActiveBuffer(currentOffset());
  };
  document.getElementById('saveBtn').onclick = () => { void saveScorecard(false); };
  document.getElementById('revealBtn').onclick = revealKey;
  document.getElementById('testToneBtn').onclick = () => { void playTestTone(); };

  window.addEventListener('keydown', e => {
    const tag = (e.target && e.target.tagName) || '';
    if (tag === 'INPUT' || tag === 'TEXTAREA' || tag === 'SELECT') return;
    if (e.code === 'Space') { e.preventDefault(); void togglePlay(); }
    else if (e.key >= '1' && e.key <= '9') {
      const idx = Number(e.key) - 1;
      if (state.round && idx < state.round.option_slots.length) switchTarget({ slot: state.round.option_slots[idx] });
    } else if (e.key === 'f' || e.key === 'F') switchTarget({ mode: 'full' });
    else if (e.key === 'i' || e.key === 'I') switchTarget({ mode: 'iso' });
    else if (e.key === 'n' || e.key === 'N') switchTarget({ mode: 'no' });
    else if (e.key === 'b' || e.key === 'B') void selectInstrument('bass');
    else if (e.key === 'g' || e.key === 'G') void selectInstrument('guitar');
    else if (e.key === 'v' || e.key === 'V') void selectInstrument('vocals');
    else if (e.key === 'd' || e.key === 'D') void selectInstrument('drums');
    else if (e.key === 'ArrowLeft') seekTo(currentOffset() - 2.0);
    else if (e.key === 'ArrowRight') seekTo(currentOffset() + 2.0);
    else if (e.key === '[') { state.loopA = currentOffset(); updateLoopUI(); }
    else if (e.key === ']') { state.loopB = currentOffset(); updateLoopUI(); }
    else if (e.key === 'l' || e.key === 'L') {
      state.loopOn = !state.loopOn; updateLoopUI();
      if (state.playing) void startActiveBuffer(currentOffset());
    } else if (e.key === 'r' || e.key === 'R') {
      state.loopOn = false; state.loopA = null; state.loopB = null; updateLoopUI();
      if (state.playing) void startActiveBuffer(currentOffset());
    }
  });

  tick();
  await loadRound(roundsInfo.default_round);
}

init();
</script>
</body>
</html>
"""


class AuditionState:
    def __init__(self, default_round: str) -> None:
        self.default_round = default_round
        self.manifest = json.loads((BENCH_ROOT / "manifest.json").read_text())
        self._wav_cache: OrderedDict[Path, bytes] = OrderedDict()
        self._wav_lock = threading.Lock()
        self._wav_cache_max = 48

    def list_rounds(self) -> list[dict[str, str]]:
        rounds = []
        for bm_path in sorted(REPORTS_DIR.glob("*_blind_map.json")):
            rid = bm_path.name[: -len("_blind_map.json")]
            if (REPORTS_DIR / f"{rid}_metrics.json").is_file():
                bm = json.loads(bm_path.read_text())
                rounds.append({"round_id": rid, "title": bm.get("title", rid)})
        return rounds

    def _load_round_files(self, round_id: str) -> tuple[dict[str, Any], dict[str, Any], Path, Path]:
        if not re.fullmatch(r"[a-z0-9_]+", round_id):
            raise KeyError(round_id)
        bm_path = REPORTS_DIR / f"{round_id}_blind_map.json"
        mt_path = REPORTS_DIR / f"{round_id}_metrics.json"
        sc_path = REPORTS_DIR / f"{round_id}_scorecard.json"
        rdir = RENDERS_DIR / round_id
        if not bm_path.is_file() or not mt_path.is_file():
            raise KeyError(round_id)
        return json.loads(bm_path.read_text()), json.loads(mt_path.read_text()), sc_path, rdir

    def get_wav_bytes(self, flac_path: Path) -> bytes:
        with self._wav_lock:
            cached = self._wav_cache.get(flac_path)
            if cached is not None:
                self._wav_cache.move_to_end(flac_path)
                return cached
        data, sr = sf.read(str(flac_path), dtype="float32", always_2d=True)
        buf = io.BytesIO()
        sf.write(buf, data, sr, format="WAV", subtype="PCM_16")
        raw = buf.getvalue()
        with self._wav_lock:
            self._wav_cache[flac_path] = raw
            self._wav_cache.move_to_end(flac_path)
            while len(self._wav_cache) > self._wav_cache_max:
                self._wav_cache.popitem(last=False)
        return raw

    def load_scorecard(self, round_id: str) -> dict[str, Any]:
        _, _, sc_path, _ = self._load_round_files(round_id)
        if sc_path.is_file():
            return json.loads(sc_path.read_text())
        return {"round_id": round_id, "clips": {}}

    def save_scorecard(self, round_id: str, payload: dict[str, Any]) -> Path:
        _, _, sc_path, _ = self._load_round_files(round_id)
        payload["round_id"] = round_id
        tmp = sc_path.with_suffix(".tmp.json")
        tmp.write_text(json.dumps(payload, indent=2) + "\n")
        tmp.replace(sc_path)
        return sc_path

    def clip_meta(self, clip_id: str) -> dict[str, Any]:
        for c in self.manifest["clips"]:
            if c["clip_id"] == clip_id:
                return {"clip_id": clip_id, "title": c["title"], "genre": c["genre"], "duration_s": c["duration_s"]}
        return {"clip_id": clip_id, "title": clip_id, "genre": "", "duration_s": 0}

    def round_payload(self, round_id: str) -> dict[str, Any]:
        """Strictly blind payload — NEVER includes real candidate names, IDs, or gate spoilers."""
        blind_map, _, sc_path, _ = self._load_round_files(round_id)
        return {
            "round_id": round_id,
            "title": blind_map["title"],
            "instruments": blind_map["instruments"],
            "clips": [self.clip_meta(cid) for cid in blind_map["clips"]],
            "option_slots": blind_map["option_slots"],
            "clip_options": {
                cid: {slot: {} for slot in blind_map["option_slots"]}
                for cid in blind_map["clips"]
            },
            "scorecard_filename": sc_path.name,
            "scorecard": self.load_scorecard(round_id),
        }

    def reveal_payload(self, round_id: str) -> dict[str, Any]:
        blind_map, metrics, _, _ = self._load_round_files(round_id)
        mapping = blind_map["per_clip_slot_to_candidate"]
        per_clip_slot_info: dict[str, dict[str, Any]] = {}
        for clip_id in blind_map["clips"]:
            per_clip_slot_info[clip_id] = {}
            for slot in blind_map["option_slots"]:
                real_id = mapping[clip_id][slot]
                cdata = metrics["candidates"][real_id]
                entry = cdata["clips"][clip_id]
                gates = entry["gates"]
                res4 = gates.get("res4")
                per_clip_slot_info[clip_id][slot] = {
                    "candidate_id": real_id,
                    "label": cdata["label"],
                    "is_raw_control": bool(cdata.get("is_raw_control", False)),
                    "is_asymmetric_probe": bool(cdata.get("is_asymmetric_probe", False)),
                    "gates_ok": bool(gates["all_gates_ok"]),
                    "max_tp": gates["max_true_peak_dbtp"],
                    "max_recon": gates["max_recon_err_dbfs"],
                    "res4_rel_db": res4["rel_db"] if res4 else None,
                    "peak_vram_gb": gates["peak_vram_gb"],
                    "projected_6min_min": gates["projected_6min_min"],
                }

        summary_rows = []
        for real_id, cdata in metrics["candidates"].items():
            rows = list(cdata["clips"].values())
            projs = sorted(r["gates"]["projected_6min_min"] for r in rows)
            med_6min = cdata.get("median_projected_6min_min")
            if med_6min is None:
                mid = len(projs) // 2
                med_6min = projs[mid] if len(projs) % 2 == 1 else (projs[mid - 1] + projs[mid]) * 0.5
            r4s = [r["gates"]["res4"]["rel_db"] for r in rows if r["gates"].get("res4")]
            summary_rows.append({
                "candidate_id": real_id,
                "label": cdata["label"],
                "is_raw_control": bool(cdata.get("is_raw_control", False)),
                "is_asymmetric_probe": bool(cdata.get("is_asymmetric_probe", False)),
                "gates_ok": all(r["gates"]["all_gates_ok"] for r in rows),
                "max_tp": round(max(r["gates"]["max_true_peak_dbtp"] for r in rows), 2),
                "max_recon": round(max(r["gates"]["max_recon_err_dbfs"] for r in rows), 2),
                "avg_res4_rel": round(sum(r4s) / len(r4s), 2) if r4s else None,
                "max_vram": round(max(r["gates"]["peak_vram_gb"] for r in rows), 2),
                "med_6min": round(float(med_6min), 2),
            })

        return {
            "round_id": round_id,
            "per_clip_slot_info": per_clip_slot_info,
            "summary_rows": summary_rows,
        }

    def resolve_audio_path(self, round_id: str, clip_id: str, slot: str, mix: str) -> Path | None:
        if not re.fullmatch(r"[a-z0-9_]+", mix):
            return None
        try:
            blind_map, _, _, rdir = self._load_round_files(round_id)
        except KeyError:
            return None
        mapping = blind_map["per_clip_slot_to_candidate"].get(clip_id)
        if not mapping or slot not in mapping:
            return None
        real_id = mapping[slot]
        p = (rdir / clip_id / real_id / f"{mix}.flac").resolve()
        if not str(p).startswith(str(rdir.resolve())):
            return None
        return p if p.is_file() else None


def make_handler(state: AuditionState):
    class Handler(BaseHTTPRequestHandler):
        def log_message(self, fmt: str, *args: Any) -> None:
            sys.stderr.write(f"[audition] {self.address_string()} - {fmt % args}\n")

        def _send_json(self, obj: Any, status: int = 200) -> None:
            raw = json.dumps(obj).encode("utf-8")
            self.send_response(status)
            self.send_header("Content-Type", "application/json; charset=utf-8")
            self.send_header("Content-Length", str(len(raw)))
            self.send_header("Cache-Control", "no-store")
            self.end_headers()
            self.wfile.write(raw)

        def _parse_audio(self, path: str) -> tuple[str, str, str, str, str] | None:
            m4 = re.fullmatch(r"/audio/([^/]+)/([^/]+)/([^/]+)/([^/]+)\.(flac|wav)", path)
            if m4:
                return m4.group(1), m4.group(2), m4.group(3), m4.group(4), m4.group(5)
            m3 = re.fullmatch(r"/audio/([^/]+)/([^/]+)/([^/]+)\.(flac|wav)", path)
            if m3:
                return state.default_round, m3.group(1), m3.group(2), m3.group(3), m3.group(4)
            return None

        def do_HEAD(self) -> None:
            parsed = urlparse(self.path)
            info = self._parse_audio(parsed.path)
            if not info:
                self.send_error(HTTPStatus.NOT_FOUND)
                return
            round_id, clip_id, slot, mix, ext = info
            p = state.resolve_audio_path(round_id, clip_id, slot, mix)
            if not p:
                self.send_error(HTTPStatus.NOT_FOUND)
                return
            if ext == "wav":
                data = state.get_wav_bytes(p)
                ctype = "audio/wav"
                clen = len(data)
            else:
                ctype = "audio/flac"
                clen = p.stat().st_size
            self.send_response(HTTPStatus.OK)
            self.send_header("Content-Type", ctype)
            self.send_header("Content-Length", str(clen))
            self.send_header("Cache-Control", "no-store")
            self.end_headers()

        def do_GET(self) -> None:
            parsed = urlparse(self.path)
            path = parsed.path
            qs = parse_qs(parsed.query)
            req_round = qs.get("round", [state.default_round])[0]
            if path == "/favicon.ico":
                self.send_response(HTTPStatus.NO_CONTENT)
                self.end_headers()
                return
            if path == "/":
                raw = HTML_PAGE.encode("utf-8")
                self.send_response(HTTPStatus.OK)
                self.send_header("Content-Type", "text/html; charset=utf-8")
                self.send_header("Content-Length", str(len(raw)))
                self.send_header("Cache-Control", "no-store")
                self.end_headers()
                self.wfile.write(raw)
                return
            if path == "/api/rounds":
                self._send_json({"default_round": state.default_round, "rounds": state.list_rounds()})
                return
            if path == "/api/round":
                try:
                    self._send_json(state.round_payload(req_round))
                except KeyError:
                    self.send_error(HTTPStatus.NOT_FOUND)
                return
            if path == "/api/reveal":
                try:
                    self._send_json(state.reveal_payload(req_round))
                except KeyError:
                    self.send_error(HTTPStatus.NOT_FOUND)
                return
            info = self._parse_audio(path)
            if info:
                round_id, clip_id, slot, mix, ext = info
                p = state.resolve_audio_path(round_id, clip_id, slot, mix)
                if not p:
                    self.send_error(HTTPStatus.NOT_FOUND)
                    return
                if ext == "wav":
                    data = state.get_wav_bytes(p)
                    ctype = "audio/wav"
                else:
                    data = p.read_bytes()
                    ctype = mimetypes.guess_type(str(p))[0] or "audio/flac"
                    if ctype == "application/octet-stream" or p.suffix == ".flac":
                        ctype = "audio/flac"
                self.send_response(HTTPStatus.OK)
                self.send_header("Content-Type", ctype)
                self.send_header("Content-Length", str(len(data)))
                self.send_header("Cache-Control", "no-store")
                self.end_headers()
                self.wfile.write(data)
                return
            self.send_error(HTTPStatus.NOT_FOUND)

        def do_POST(self) -> None:
            parsed = urlparse(self.path)
            if parsed.path != "/api/scorecard":
                self.send_error(HTTPStatus.NOT_FOUND)
                return
            qs = parse_qs(parsed.query)
            req_round = qs.get("round", [state.default_round])[0]
            length = int(self.headers.get("Content-Length", "0"))
            raw = self.rfile.read(length) if length > 0 else b"{}"
            payload = json.loads(raw.decode("utf-8"))
            try:
                sc_path = state.save_scorecard(req_round, payload)
            except KeyError:
                self.send_error(HTTPStatus.NOT_FOUND)
                return
            self._send_json({"ok": True, "path": str(sc_path)})

    return Handler


def main() -> int:
    ap = argparse.ArgumentParser(description="PROTOTYPE (#125): Blind A/B Web Audio audition server")
    ap.add_argument("--round", default="stage1_vocals", help="Round ID (e.g. stage1_vocals)")
    ap.add_argument("--host", default="127.0.0.1")
    ap.add_argument("--port", type=int, default=8765)
    args = ap.parse_args()

    state = AuditionState(args.round)
    server = ThreadingHTTPServer((args.host, args.port), make_handler(state))
    print(f"Blind A/B audition server running at http://{args.host}:{args.port} (round={args.round})", flush=True)
    try:
        server.serve_forever()
    except KeyboardInterrupt:
        print("\nShutting down.", flush=True)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
