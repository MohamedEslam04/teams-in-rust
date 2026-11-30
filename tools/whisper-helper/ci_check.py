"""CI checks for ironteams-whisper (.github/workflows/whisper-helper.yml). Standard library only.

  python3 ci_check.py fixtures <speech.wav> <out dir>
      Writes the 16 kHz mono f32le fixtures: clip.f32 (the speech), long.f32 (the speech five
      times with 1 s of silence between, about 60 s), offset.f32 (5 s of silence, then the
      speech) and silence.f32 (2 s of silence). The WAV must be 16 kHz mono 16-bit PCM.

  python3 ci_check.py check --bin <helper> --models <dir> --fixtures <dir> --version <v>
      Runs the checks of the design's slice 1, item 4, steps 1 to 6, against one build.
"""

import argparse
import array
import json
import os
import subprocess
import sys
import tempfile
import threading
import time
import wave

RATE = 16000
MODEL = "ggml-large-v3-turbo-q8_0.bin"
VAD_MODEL = "ggml-silero-v6.2.0.bin"


def to_f32(samples):
    out = array.array("f", samples)
    if sys.byteorder != "little":
        out.byteswap()
    return out.tobytes()


def fixtures(wav_path, out_dir):
    with wave.open(wav_path, "rb") as w:
        if (w.getnchannels(), w.getsampwidth(), w.getframerate()) != (1, 2, RATE):
            sys.exit(f"{wav_path}: need 16 kHz mono 16-bit PCM")
        pcm = array.array("h", w.readframes(w.getnframes()))
    if sys.byteorder != "little":
        pcm.byteswap()
    speech = [s / 32768.0 for s in pcm]
    gap = [0.0] * RATE
    os.makedirs(out_dir, exist_ok=True)
    files = {
        "clip.f32": speech,
        "long.f32": (speech + gap) * 4 + speech,
        "offset.f32": [0.0] * (5 * RATE) + speech,
        "silence.f32": [0.0] * (2 * RATE),
    }
    for name, samples in files.items():
        with open(os.path.join(out_dir, name), "wb") as f:
            f.write(to_f32(samples))
        print(f"{name}: {len(samples) / RATE:.1f} s")


class Failed(Exception):
    pass


def expect(ok, what):
    if not ok:
        raise Failed(what)
    print(f"ok: {what}")


def parse_lines(raw):
    """Every stdout line is one UTF-8 JSON object with a "t" field."""
    out = []
    for line in raw.splitlines():
        obj = json.loads(line.decode("utf-8"))
        if not isinstance(obj, dict) or "t" not in obj:
            raise Failed(f"not a protocol line: {line!r}")
        out.append(obj)
    return out


def run_job(args, pcm_path):
    """Runs one transcription; returns (exit code, [(seconds since start, line)])."""
    with open(pcm_path, "rb") as f:
        pcm = f.read()
    cmd = [args.bin, "--model", os.path.join(args.models, MODEL),
           "--vad-model", os.path.join(args.models, VAD_MODEL),
           "--cpu", "--threads", str(os.cpu_count() or 4), "--language", args.language]
    lines = []
    with tempfile.TemporaryFile() as err:
        start = time.monotonic()
        proc = subprocess.Popen(cmd, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=err)

        def read():
            for line in proc.stdout:
                lines.append((time.monotonic() - start, line))

        reader = threading.Thread(target=read, daemon=True)
        reader.start()
        proc.stdin.write(pcm)
        proc.stdin.close()
        try:
            code = proc.wait(timeout=1200)
        except subprocess.TimeoutExpired:
            proc.kill()
            raise Failed(f"{pcm_path}: no exit within 20 minutes")
        reader.join(timeout=10)
        err.seek(0)
        stderr = err.read().decode("utf-8", "replace")
    parsed = [(t, parse_lines(line)[0]) for t, line in lines]
    print(f"--- {os.path.basename(pcm_path)}: exit {code}")
    for t, obj in parsed:
        print(f"  {t:7.2f}s {json.dumps(obj, ensure_ascii=False)}")
    if stderr.strip():
        print("  stderr (last 20 lines):")
        for line in stderr.strip().splitlines()[-20:]:
            print(f"    {line}")
    return code, parsed


def check_job(code, parsed, name):
    objs = [o for _, o in parsed]
    expect(code == 0, f"{name}: exit 0")
    expect(objs and objs[0]["t"] == "ready" and isinstance(objs[0].get("load_ms"), int), f"{name}: ready first")
    expect(objs[-1]["t"] == "done", f"{name}: done last")
    segs = [o for o in objs if o["t"] == "segment"]
    expect([s["i"] for s in segs] == list(range(len(segs))), f"{name}: segment numbers 0, 1, 2, ...")
    for s in segs:
        if not (0 <= s["t0_ms"] <= s["t1_ms"] and 0.0 <= s["p"] <= 1.0 and 0.0 <= s["no_speech"] <= 1.0):
            raise Failed(f"{name}: bad segment {s}")
    pcts = [o["pct"] for o in objs if o["t"] == "progress"]
    expect(pcts == sorted(pcts) and all(0 <= p <= 100 for p in pcts), f"{name}: progress rises within 0..100")
    return segs, objs[-1]


def check(args):
    run = lambda *a, **kw: subprocess.run([args.bin, *a], capture_output=True, **kw)

    # 1. --version
    r = run("--version", timeout=60)
    expect(r.returncode == 0 and r.stdout.decode().strip() == f"ironteams-whisper {args.version}",
           f"--version prints 'ironteams-whisper {args.version}' (got {r.stdout!r})")

    # 2. --self-test
    r = run("--self-test", timeout=60)
    print(r.stdout.decode("utf-8", "replace"))
    expect(r.returncode == 0, "--self-test exits 0")

    # 3. --list-devices: 0 (devices, then done) or 4 (no GPU runtime), within 30 s (--list-timeout)
    t = time.monotonic()
    try:
        r = run("--list-devices", timeout=args.list_timeout)
    except subprocess.TimeoutExpired:
        # Diagnose: how long does it really take, and what does it say?
        t = time.monotonic()
        try:
            r = run("--list-devices", timeout=600)
            msg = f"exit {r.returncode} after {time.monotonic() - t:.1f} s"
        except subprocess.TimeoutExpired as e:
            r, msg = e, "no exit within 600 s"
        print(f"--list-devices without a time limit: {msg}")
        print("stdout:", (r.stdout or b"").decode("utf-8", "replace"))
        print("stderr:", (r.stderr or b"").decode("utf-8", "replace")[-4000:])
        raise Failed(f"--list-devices took more than {args.list_timeout} s")
    print(f"--list-devices: {time.monotonic() - t:.1f} s")
    objs = parse_lines(r.stdout)
    print(json.dumps(objs, ensure_ascii=False))
    expect(r.returncode in (0, 4), f"--list-devices exits 0 or 4 (got {r.returncode})")
    if r.returncode == 0:
        expect(objs and objs[-1]["t"] == "done" and all(o["t"] == "device" for o in objs[:-1]),
               "--list-devices: device lines, then done")
    else:
        expect(objs and objs[-1]["t"] == "error" and objs[-1]["code"] == "no-gpu-runtime",
               "--list-devices exit 4: a no-gpu-runtime error line")
        print("::warning::The GPU runtime is missing on this runner: the model checks are skipped "
              "for this build (it exits 4 for every job here).")
        return

    fx = lambda name: os.path.join(args.fixtures, name)

    # 4. Silence: done with speech_ms 0 and no segment
    code, parsed = run_job(args, fx("silence.f32"))
    segs, done = check_job(code, parsed, "silence")
    expect(not segs and done["speech_ms"] == 0, "silence: no segment, speech_ms 0")

    # 5. The ~60 s fixture: segments before done, the first before half of the total time. Times
    #    count from `ready`: model loading is reported apart (load_ms), and on a Metal build it
    #    includes compiling the Metal library, which takes 30+ s on a paravirtual CI GPU.
    code, parsed = run_job(args, fx("long.f32"))
    segs, done = check_job(code, parsed, "long")
    expect(len(segs) > 0 and done["speech_ms"] > 0, "long: segments and speech")
    expect("".join(s["text"] for s in segs).strip() != "", "long: some text")
    t_ready = parsed[0][0]
    t_first = next(t for t, o in parsed if o["t"] == "segment") - t_ready
    t_done = parsed[-1][0] - t_ready
    expect(t_first < t_done / 2, f"long: first segment at {t_first:.1f} s after ready, before half of {t_done:.1f} s")
    chunk_ends = sum(1 for _, o in parsed if o["t"] == "progress")
    expect(chunk_ends >= 2, f"long: chunked ({chunk_ends} chunks)")

    # 6. Times on the original audio: 5 s of silence in front moves the first segment by 5000 ms
    code, parsed = run_job(args, fx("clip.f32"))
    clip_segs, _ = check_job(code, parsed, "clip")
    code, parsed = run_job(args, fx("offset.f32"))
    off_segs, _ = check_job(code, parsed, "offset")
    expect(clip_segs and off_segs, "clip and offset: segments")
    shift = off_segs[0]["t0_ms"] - clip_segs[0]["t0_ms"]
    expect(abs(shift - 5000) <= 300, f"offset: first segment moved by {shift} ms (5000 +- 300)")


def main():
    p = argparse.ArgumentParser()
    sub = p.add_subparsers(dest="cmd", required=True)
    f = sub.add_parser("fixtures")
    f.add_argument("wav")
    f.add_argument("out")
    c = sub.add_parser("check")
    c.add_argument("--bin", required=True)
    c.add_argument("--models", required=True)
    c.add_argument("--fixtures", required=True)
    c.add_argument("--version", required=True)
    c.add_argument("--language", default="en")
    c.add_argument("--list-timeout", type=int, default=30)
    args = p.parse_args()
    if args.cmd == "fixtures":
        fixtures(args.wav, args.out)
        return
    try:
        check(args)
    except (Failed, subprocess.TimeoutExpired, json.JSONDecodeError, UnicodeDecodeError, IndexError, KeyError) as e:
        print(f"::error::{e}")
        sys.exit(1)
    print("all checks passed")


if __name__ == "__main__":
    main()
