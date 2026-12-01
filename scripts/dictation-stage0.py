#!/usr/bin/env python3
"""Stage 0 of composer dictation: can the installed Whisper helper keep up, and is it accurate?

Run it on your own recordings, with no build: it cuts each clip at its pauses the way the app
does (crates/stt/src/dictation.rs, the `Cutter`), plays the clip in real time as if you were
speaking it, and feeds each part to a helper process that was started early and has already
loaded the model (a "loaded spare"), one process at a time. It prints, per clip:

* the model load time;
* the warm speed R: helper work time per second of audio, with the model already loaded;
* the time from "stop" (the end of the clip) to the last text, the number the 5 s target is about;
* how many of the English words of your reference text came out in Latin letters;
* the word error rate against your reference text (folded the way the app folds text).

Nothing is written to disk: the audio goes from the file (or ffmpeg's output) to the helper's
stdin through memory. Standard library only; run it isolated:

    python3 -I scripts/dictation-stage0.py clip1.wav clip2.m4a

Each clip may have a reference text next to it with the same name and `.txt` (`clip1.txt`):
what you said, written by hand. WAV files (16-bit PCM, any rate, mono or stereo) are read
directly; anything else is decoded by `ffmpeg` if it is on PATH.

The helper and the models are found in IronTeams' data folder (Settings > Speech to text must
have downloaded them); pass --data-dir, or --helper/--model/--vad-model, to point elsewhere.
The helper is the installed one (no prompt flag), so this measures prompt-free accuracy only.

Suggested set (docs/egm/concepts_brief_dictation.md, stage 0): a 60-90 s mixed Arabic and
English message, a 10 s clip, a clip with 5 s of silence in the middle, and a noisy clip.
"""

import argparse
import array
import glob
import json
import math
import os
import queue
import re
import shutil
import subprocess
import sys
import threading
import time
import wave

RATE = 16_000

# The cut policy: the same values as crates/stt/src/dictation.rs (keep them in step; both are
# provisional until this script has been run on real speech).
FRAME_MS = 20
PAUSE_MS = 600
MIN_PART_MS = 3_500
MAX_PART_MS = 8_000
QUIET_SEARCH_MS = 1_500
QUIET_WINDOW_MS = 200
PRE_ROLL_MS = 300
QUIET_LEVEL = 0.01
NOISE_FACTOR = 2.5
NOISE_WINDOW_MS = 3_000
NOISE_MAX = 0.03
NOISE_START = 0.003
START_FRAMES = 3


# ---- audio ------------------------------------------------------------------------------------


def read_wav(path):
    """Mono float samples at 16 kHz from a 16-bit PCM WAV file."""
    with wave.open(path, "rb") as w:
        if w.getsampwidth() != 2:
            raise ValueError(f"{path}: only 16-bit PCM WAV is read directly (use ffmpeg)")
        channels, rate, n = w.getnchannels(), w.getframerate(), w.getnframes()
        raw = array.array("h")
        raw.frombytes(w.readframes(n))
    if sys.byteorder == "big":
        raw.byteswap()
    mono = [
        sum(raw[i + c] for c in range(channels)) / (channels * 32768.0)
        for i in range(0, len(raw) - channels + 1, channels)
    ]
    return resample(mono, rate)


def resample(samples, rate):
    """Linear resampling to 16 kHz. Good enough for timing and for Whisper's own front end; the app
    uses a windowed sinc (`stt::audio::to_16k`)."""
    if rate == RATE or not samples:
        return samples
    n = int(len(samples) * RATE / rate)
    step = rate / RATE
    out = []
    for i in range(n):
        x = i * step
        j = int(x)
        f = x - j
        a = samples[j]
        b = samples[j + 1] if j + 1 < len(samples) else a
        out.append(a + (b - a) * f)
    return out


def read_ffmpeg(path):
    """Decodes any file ffmpeg reads to 16 kHz mono float, through a pipe (no file written)."""
    ffmpeg = shutil.which("ffmpeg")
    if not ffmpeg:
        raise ValueError(f"{path}: not a WAV file and ffmpeg is not on PATH")
    out = subprocess.run(
        [ffmpeg, "-nostdin", "-v", "error", "-i", path, "-f", "f32le", "-ac", "1", "-ar", str(RATE), "-"],
        stdout=subprocess.PIPE,
        check=True,
    ).stdout
    samples = array.array("f")
    samples.frombytes(out[: len(out) - len(out) % 4])
    if sys.byteorder == "big":
        samples.byteswap()
    return list(samples)


def read_audio(path):
    if path.lower().endswith(".wav"):
        try:
            return read_wav(path)
        except (wave.Error, ValueError):
            pass
    return read_ffmpeg(path)


# ---- the cut policy ---------------------------------------------------------------------------


def cut(samples):
    """The parts of a clip, as (start, end) sample offsets, cut the way the app's `Cutter` cuts:
    at a pause of PAUSE_MS once a part is MIN_PART_MS long; at MAX_PART_MS at the quietest
    QUIET_WINDOW_MS of the last QUIET_SEARCH_MS. Silence before speech is dropped down to
    PRE_ROLL_MS; a part with no loud frame is never sent."""
    frame = RATE * FRAME_MS // 1000
    pause = PAUSE_MS // FRAME_MS
    min_frames = MIN_PART_MS // FRAME_MS
    max_frames = MAX_PART_MS // FRAME_MS
    search = QUIET_SEARCH_MS // FRAME_MS
    window = QUIET_WINDOW_MS // FRAME_MS
    pre_roll = PRE_ROLL_MS // FRAME_MS
    recent = []  # levels of the last NOISE_WINDOW_MS, for the noise floor
    start = 0  # first frame of the open part
    levels, loud = [], []  # of the open part's frames
    speech = False
    loud_run = quiet_run = 0
    parts = []
    total = len(samples) // frame
    for k in range(total):
        chunk = samples[k * frame : (k + 1) * frame]
        rms = math.sqrt(sum(s * s for s in chunk) / frame)
        floor = min(min(recent), NOISE_MAX) if recent else NOISE_START
        is_loud = rms >= max(QUIET_LEVEL, floor * NOISE_FACTOR)
        recent.append(rms)
        if len(recent) > NOISE_WINDOW_MS // FRAME_MS:
            recent.pop(0)
        levels.append(rms)
        loud.append(is_loud)
        loud_run = loud_run + 1 if is_loud else 0
        quiet_run = 0 if is_loud else quiet_run + 1
        if not speech:
            if loud_run >= START_FRAMES:
                speech = True
            elif not is_loud and len(levels) > pre_roll:
                drop = len(levels) - pre_roll
                start += drop
                del levels[:drop], loud[:drop]
            continue
        at = None
        if quiet_run >= pause and len(levels) >= min_frames:
            at = len(levels) - quiet_run // 2
        elif len(levels) >= max_frames:
            lo = max(0, len(levels) - search)
            best, best_at = None, len(levels)
            for w in range(lo, len(levels) - window + 1):
                s = sum(levels[w : w + window])
                if best is None or s < best:
                    best, best_at = s, w + window // 2
            at = best_at
        if at is not None:
            parts.append((start * frame, (start + at) * frame))
            start += at
            del levels[:at], loud[:at]
            speech = any(loud)
            quiet_run = 0
            for flag in reversed(loud):
                if flag:
                    break
                quiet_run += 1
    if speech and levels:
        parts.append((start * frame, (start + len(levels)) * frame))
    return parts


# ---- text -------------------------------------------------------------------------------------


def fold(s):
    """`stt::rules::fold`: lower case, Arabic diacritics and tatweel out, alef forms unified, every
    other non-letter-or-digit a space, spaces collapsed."""
    out = []
    for c in s.lower():
        o = ord(c)
        if 0x064B <= o <= 0x065F or o in (0x0670, 0x0640):
            continue
        if c in "أإآٱ":
            c = "ا"
        out.append(c if c.isalnum() else " ")
    return " ".join("".join(out).split())


def wer(ref, hyp):
    r, h = fold(ref).split(), fold(hyp).split()
    if not r:
        return None
    d = list(range(len(h) + 1))
    for i in range(1, len(r) + 1):
        prev, d[0] = d[0], i
        for j in range(1, len(h) + 1):
            cur = min(d[j] + 1, d[j - 1] + 1, prev + (r[i - 1] != h[j - 1]))
            prev, d[j] = d[j], cur
    return d[len(h)] / len(r)


LATIN = re.compile(r"[A-Za-z][A-Za-z0-9'.+#-]*")


def english_kept(ref, hyp):
    """English words of the reference, and how many of them the output has in Latin letters."""
    words = {w.lower().strip(".'-") for w in LATIN.findall(ref)}
    words.discard("")
    out = {w.lower().strip(".'-") for w in LATIN.findall(hyp)}
    return len(words & out), len(words)


# ---- the helper -------------------------------------------------------------------------------


class Spare:
    """A helper started before its audio: it loads the model and waits on stdin."""

    def __init__(self, args):
        self.started = time.monotonic()
        self.proc = subprocess.Popen(
            helper_args(args),
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.DEVNULL,
        )
        self.lines = queue.Queue()
        threading.Thread(target=self._read, daemon=True).start()

    def _read(self):
        for raw in self.proc.stdout:
            try:
                self.lines.put(json.loads(raw.decode("utf-8", "replace")))
            except ValueError:
                pass
        self.lines.put(None)

    def feed(self, samples):
        data = array.array("f", samples)
        if sys.byteorder == "big":
            data.byteswap()

        def write():
            try:
                self.proc.stdin.write(data.tobytes())
                self.proc.stdin.close()
            except OSError:
                pass

        threading.Thread(target=write, daemon=True).start()

    def kill(self):
        if self.proc.poll() is None:
            self.proc.kill()
        self.proc.wait()


def helper_args(args):
    out = [args.helper, "--model", args.model, "--vad-model", args.vad_model, "--threads", str(args.threads)]
    out += ["--cpu"] if args.device is None else ["--device", str(args.device)]
    return out + ["--language", "ar"]


def run_clip(args, path):
    samples = read_audio(path)
    audio_s = len(samples) / RATE
    parts = cut(samples)
    ref_path = os.path.splitext(path)[0] + ".txt"
    ref = open(ref_path, encoding="utf-8").read() if os.path.exists(ref_path) else None

    print(f"\n== {os.path.basename(path)}: {audio_s:.1f} s, {len(parts)} parts")
    t0 = time.monotonic()  # the key press
    spare = Spare(args)
    load_ms = None
    texts, works = [], []
    last_text_at = t0
    for n, (a, b) in enumerate(parts):
        # The part exists once the user has spoken to its end (real time unless --fast).
        if not args.fast:
            wait = t0 + b / RATE - time.monotonic()
            if wait > 0:
                time.sleep(wait)
        fed = time.monotonic()
        spare.feed(samples[a:b])
        segs, speech_ms = [], None
        while True:
            line = spare.lines.get()
            if line is None:
                break
            t = line.get("t")
            if t == "ready" and load_ms is None:
                load_ms = line.get("load_ms")
            elif t == "segment":
                segs.append(line.get("text", "").strip())
            elif t == "done":
                speech_ms = line.get("speech_ms", 0)
                break
            elif t == "error":
                print(f"   part {n}: helper error {line.get('code')}: {line.get('msg')}")
                break
        spare.kill()
        work = time.monotonic() - fed
        part_s = (b - a) / RATE
        works.append((part_s, work))
        text = " ".join(s for s in segs if s)
        if speech_ms and text:
            texts.append(text)
            last_text_at = time.monotonic()
        print(f"   part {n}: {a / RATE:6.1f}-{b / RATE:6.1f} s  work {work:5.2f} s  R {work / part_s:4.2f}  {text[:70]}")
        # The next spare loads while the user goes on speaking.
        if n + 1 < len(parts):
            spare = Spare(args)
    if not parts:
        spare.kill()
    stop_at = t0 + audio_s if not args.fast else t0
    hyp = " ".join(texts)
    total_audio = sum(p for p, _ in works)
    total_work = sum(w for _, w in works)
    print(f"   load: {load_ms} ms")
    if total_audio:
        print(f"   warm R: {total_work / total_audio:.2f} (work time per second of audio)")
    if not args.fast:
        print(f"   stop to last text: {max(0.0, last_text_at - stop_at):.1f} s (target: 5 s)")
    print(f"   text: {hyp}")
    if ref is not None:
        kept, total = english_kept(ref, hyp)
        rate = wer(ref, hyp)
        print(f"   English words in Latin letters: {kept} of {total}")
        if rate is not None:
            print(f"   word error rate: {rate * 100:.0f}%")
    else:
        print(f"   (no {os.path.basename(ref_path)}: accuracy not measured)")


def default_data_dir():
    if sys.platform == "win32":
        return os.path.join(os.environ.get("APPDATA", ""), "ironteams", "data")
    if sys.platform == "darwin":
        return os.path.expanduser("~/Library/Application Support/ironteams")
    return os.path.join(os.environ.get("XDG_DATA_HOME") or os.path.expanduser("~/.local/share"), "ironteams")


def find_helper(data_dir):
    exe = "ironteams-whisper.exe" if sys.platform == "win32" else "ironteams-whisper"
    for build in ("vulkan", "metal", "cpu"):
        found = sorted(glob.glob(os.path.join(data_dir, "tools", "ironteams-whisper-*", build, exe)))
        if found:
            return found[-1]
    return None


def main():
    p = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    p.add_argument("clips", nargs="+", help="recordings (WAV, or anything ffmpeg reads)")
    p.add_argument("--data-dir", default=default_data_dir(), help="IronTeams' data folder")
    p.add_argument("--helper", help="the ironteams-whisper program")
    p.add_argument("--model", help="the Whisper model file")
    p.add_argument("--vad-model", help="the Silero VAD model file")
    p.add_argument("--device", type=int, help="GPU index (as --list-devices numbers it); CPU when left out")
    p.add_argument("--threads", type=int, default=max(1, min(8, (os.cpu_count() or 1) * 2 // 3)))
    p.add_argument("--fast", action="store_true", help="do not play the clips in real time")
    args = p.parse_args()
    models = os.path.join(args.data_dir, "models", "whisper")
    args.helper = args.helper or find_helper(args.data_dir)
    args.model = args.model or os.path.join(models, "ggml-large-v3-turbo-q8_0.bin")
    args.vad_model = args.vad_model or os.path.join(models, "ggml-silero-v6.2.0.bin")
    for name in ("helper", "model", "vad_model"):
        if not getattr(args, name) or not os.path.isfile(getattr(args, name)):
            sys.exit(f"{name.replace('_', '-')} not found: {getattr(args, name)} (see --help)")
    print(f"helper {args.helper}, {'CPU' if args.device is None else f'GPU {args.device}'}, {args.threads} threads")
    for clip in args.clips:
        run_clip(args, clip)


if __name__ == "__main__":
    main()
