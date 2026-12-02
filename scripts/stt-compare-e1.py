#!/usr/bin/env python3
"""Gate E1: is ElevenLabs more accurate than the installed Whisper on your own voice messages?

No app code and no build: each recording goes through IronTeams' installed Whisper helper (the
whole clip at once, as the Transcribe button does) and through ElevenLabs' speech-to-text API,
and both texts are scored against a reference you wrote by hand. It prints, per clip and in
total, the word error rate (WER) of each engine and how many of your English words came out in
Latin letters, then the gate's verdict (docs/egm/concepts_brief_elevenlabs_stt.md, Gate E1):

    pass when ElevenLabs makes at least 20% fewer word errors than Whisper,
    over at least 20 clips that have a reference.

Run it isolated, with your ElevenLabs key in the environment (it is sent only to ElevenLabs'
hosts, never printed or written; a key made on a data-residency stack is matched to its regional
host first, with requests that carry no audio):

    ELEVENLABS_API_KEY=... python3 -I scripts/stt-compare-e1.py clip1.m4a clip2.wav ...

Send only your own recordings: the audio goes to ElevenLabs. Each clip needs a reference text
next to it with the same name and `.txt` (`clip1.txt`): what was said, written by hand. WAV
files are read directly; anything else is decoded by `ffmpeg` (on PATH) for Whisper, and sent
to ElevenLabs as it is. `--json out.json` also writes every text and number, for the record.

Without references (no time to write them), `--blind pairs.md` writes each clip's two texts as
"A" and "B" in a random order: read them, mark the better one, and the `--json` file says which
engine each letter was. This is a preference check, weaker than the WER gate.

Both texts are folded the same way before scoring: lower case, Arabic diacritics and tatweel
out, alef forms unified, ة as ه, ى as ي, Arabic-Indic digits as 0-9, other non-letters as
spaces. Standard library only.
"""

import argparse
import importlib.util
import json
import os
import random
import sys
import time
import urllib.error
import urllib.request
import uuid

HERE = os.path.dirname(os.path.abspath(__file__))


def stage0():
    """The dictation stage 0 script: its audio reading, helper and Whisper defaults."""
    spec = importlib.util.spec_from_file_location("stage0", os.path.join(HERE, "dictation-stage0.py"))
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


S0 = stage0()

# ---- text -------------------------------------------------------------------------------------

DIGITS = {ord(a): str(i) for i, a in enumerate("٠١٢٣٤٥٦٧٨٩")}
DIGITS.update({ord(a): str(i) for i, a in enumerate("۰۱۲۳۴۵۶۷۸۹")})


def fold(s):
    s = s.translate(DIGITS).replace("ة", "ه").replace("ى", "ي")
    return S0.fold(s)


def wer_counts(ref, hyp):
    """(edits, reference words): Levenshtein distance over folded words."""
    r, h = fold(ref).split(), fold(hyp).split()
    d = list(range(len(h) + 1))
    for i in range(1, len(r) + 1):
        prev, d[0] = d[0], i
        for j in range(1, len(h) + 1):
            cur = min(d[j] + 1, d[j - 1] + 1, prev + (r[i - 1] != h[j - 1]))
            prev, d[j] = d[j], cur
    return d[len(h)], len(r)


# ---- Whisper (the installed helper, one run per clip) ------------------------------------------


def whisper(args, samples):
    spare = S0.Spare(args)
    spare.feed(samples)
    texts, error = [], None
    started = time.monotonic()
    while True:
        line = spare.lines.get()
        if line is None:
            break
        t = line.get("t")
        if t == "segment":
            texts.append(line.get("text", "").strip())
        elif t == "done":
            break
        elif t == "error":
            error = f"{line.get('code')}: {line.get('msg')}"
            break
    spare.kill()
    return " ".join(x for x in texts if x), error, time.monotonic() - started


# ---- ElevenLabs ---------------------------------------------------------------------------------


def multipart(fields, file_field, file_name, file_bytes):
    """`fields` is a list of (name, value): a list field repeats its name."""
    boundary = uuid.uuid4().hex
    out = bytearray()
    for k, v in fields:
        out += f"--{boundary}\r\nContent-Disposition: form-data; name=\"{k}\"\r\n\r\n{v}\r\n".encode()
    if file_field:
        out += (
            f"--{boundary}\r\nContent-Disposition: form-data; name=\"{file_field}\"; "
            f"filename=\"{os.path.basename(file_name)}\"\r\nContent-Type: application/octet-stream\r\n\r\n"
        ).encode()
        out += file_bytes + b"\r\n"
    out += f"--{boundary}--\r\n".encode()
    return bytes(out), f"multipart/form-data; boundary={boundary}"


class NoRedirect(urllib.request.HTTPRedirectHandler):
    """The key header must never follow a redirect to another host."""

    def redirect_request(self, *a, **k):
        return None


REGIONS = [
    "https://api.elevenlabs.io",
    "https://api.us.elevenlabs.io",
    "https://api.eu.residency.elevenlabs.io",
    "https://api.in.residency.elevenlabs.io",
    "https://api.sg.residency.elevenlabs.io",
]


def find_host(key, timeout):
    """The host this key belongs to: a key made on a data-residency stack is refused by the global
    one ("401 ... data residency stack"). Each host is asked for its model list (no audio): the
    key's own host answers 200 (or 403 when the key may not list models), the others 401."""
    opener = urllib.request.build_opener(NoRedirect)
    for host in REGIONS:
        req = urllib.request.Request(host + "/v1/models", method="GET")
        req.add_header("xi-api-key", key)
        try:
            with opener.open(req, timeout=timeout):
                print(f"   {host}: accepts the key")
                return host
        except urllib.error.HTTPError as e:
            print(f"   {host}: HTTP {e.code}")
            if e.code != 401:
                return host
        except (urllib.error.URLError, OSError) as e:
            print(f"   {host}: unreachable ({e})")
    return None


def elevenlabs(args, path, key):
    # docs: elevenlabs.io/docs/api-reference/speech-to-text/convert (read 2026-12-02)
    fields = [("model_id", args.model_id), ("tag_audio_events", "false"), ("diarize", "false")]
    if args.language:
        fields.append(("language_code", args.language))
    for code in filter(None, (c.strip() for c in args.secondary.split(","))):
        fields.append(("secondary_language_codes", code))
    with open(path, "rb") as f:
        body, ctype = multipart(fields, "file", path, f.read())
    req = urllib.request.Request(args.url, data=body, method="POST")
    req.add_header("xi-api-key", key)
    req.add_header("Content-Type", ctype)
    opener = urllib.request.build_opener(NoRedirect)
    started = time.monotonic()
    # The regional host sometimes never answers the connection (seen: 3 of 8 timed out after
    # 135 s): a shorter wait per try, and up to 3 tries.
    last = None
    for _ in range(3):
        try:
            with opener.open(req, timeout=args.timeout) as resp:
                data = json.loads(resp.read().decode("utf-8"))
            return data.get("text", "").strip(), None, time.monotonic() - started, data.get("language_code")
        except urllib.error.HTTPError as e:
            detail = e.read()[:300].decode("utf-8", "replace")
            if e.code < 500 and e.code != 429:
                return "", f"HTTP {e.code}: {detail}", time.monotonic() - started, None
            last = f"HTTP {e.code}: {detail}"
        except (urllib.error.URLError, OSError, ValueError) as e:
            last = f"request failed: {e}"
        time.sleep(2)
    return "", last, time.monotonic() - started, None


# ---- the gate -------------------------------------------------------------------------------------


def main():
    p = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    p.add_argument("clips", nargs="+", help="your own recordings, each with a .txt reference")
    p.add_argument("--data-dir", default=S0.default_data_dir(), help="IronTeams' data folder")
    p.add_argument("--helper", help="the ironteams-whisper program")
    p.add_argument("--model", help="the Whisper model file")
    p.add_argument("--vad-model", help="the Silero VAD model file")
    p.add_argument("--device", type=int, help="GPU index for Whisper; CPU when left out")
    p.add_argument("--threads", type=int, default=max(1, min(8, (os.cpu_count() or 1) * 2 // 3)))
    p.add_argument("--url", help="ElevenLabs' endpoint (found from the key's region when left out)")
    p.add_argument("--model-id", default="scribe_v3", help="ElevenLabs' speech-to-text model (scribe_v1 is deprecated)")
    p.add_argument("--language", default="ara", help="language code sent to ElevenLabs ('' to let it detect)")
    p.add_argument("--secondary", default="eng", help="other languages expected in the speech, comma separated ('' for none)")
    p.add_argument("--timeout", type=float, default=60, help="seconds per try (3 tries)")
    p.add_argument("--min-clips", type=int, default=20)
    p.add_argument("--min-drop", type=float, default=0.20, help="relative WER drop needed to pass")
    p.add_argument("--json", help="write every text and number to this file")
    p.add_argument("--blind", help="write the two texts of each clip as A and B, in a random order, to this file")
    args = p.parse_args()

    key = os.environ.get("ELEVENLABS_API_KEY", "").strip()
    if not key:
        sys.exit("ELEVENLABS_API_KEY is not set")
    if not args.url:
        host = find_host(key, 30)
        if not host:
            sys.exit("no ElevenLabs host accepted this key (wrong key, or no network)")
        args.url = host + "/v1/speech-to-text"
        print(f"ElevenLabs host for this key: {host}")
    models = os.path.join(args.data_dir, "models", "whisper")
    args.helper = args.helper or S0.find_helper(args.data_dir)
    args.model = args.model or os.path.join(models, "ggml-large-v3-turbo-q8_0.bin")
    args.vad_model = args.vad_model or os.path.join(models, "ggml-silero-v6.2.0.bin")
    for name in ("helper", "model", "vad_model"):
        if not getattr(args, name) or not os.path.isfile(getattr(args, name)):
            sys.exit(f"{name.replace('_', '-')} not found: {getattr(args, name)} (see --help)")

    totals = {"whisper": [0, 0], "elevenlabs": [0, 0]}
    english = {"whisper": [0, 0], "elevenlabs": [0, 0]}
    scored, record = 0, []
    for path in args.clips:
        ref_path = os.path.splitext(path)[0] + ".txt"
        ref = open(ref_path, encoding="utf-8").read() if os.path.exists(ref_path) else None
        samples = S0.read_audio(path)
        print(f"\n== {os.path.basename(path)}: {len(samples) / S0.RATE:.1f} s")
        w_text, w_err, w_s = whisper(args, samples)
        e_text, e_err, e_s, e_lang = elevenlabs(args, path, key)
        if e_err and any(k in e_err for k in ("missing_permissions", "invalid_api_key", "insufficient_credits")):
            # The key itself is refused: every other clip would upload for nothing.
            sys.exit(f"ElevenLabs refused the key: {e_err}\n"
                     "Give the key the Speech to Text permission (ElevenLabs > Developers > API Keys).")
        row = {"clip": path, "reference": ref, "whisper": w_text, "elevenlabs": e_text,
               "whisper_error": w_err, "elevenlabs_error": e_err, "whisper_s": w_s,
               "elevenlabs_s": e_s, "elevenlabs_language": e_lang}
        for engine, text, err, secs in (("whisper", w_text, w_err, w_s), ("elevenlabs", e_text, e_err, e_s)):
            print(f"   {engine:10} {secs:5.1f} s  {err or text}")
        if ref is None:
            print(f"   (no {os.path.basename(ref_path)}: not scored)")
        elif w_err or e_err:
            print("   (an engine failed: not scored)")
        else:
            scored += 1
            for engine, text in (("whisper", w_text), ("elevenlabs", e_text)):
                edits, words = wer_counts(ref, text)
                kept, total = S0.english_kept(ref, text)
                totals[engine][0] += edits
                totals[engine][1] += words
                english[engine][0] += kept
                english[engine][1] += total
                row[f"{engine}_wer"] = edits / words if words else None
                print(f"   {engine:10} WER {edits / max(words, 1) * 100:5.1f}%  English kept {kept}/{total}")
        if not (w_err or e_err):
            row["a"] = random.choice(["whisper", "elevenlabs"])
        record.append(row)

    print("\n== total")
    rates = {}
    for engine in ("whisper", "elevenlabs"):
        edits, words = totals[engine]
        rates[engine] = edits / words if words else None
        kept, total = english[engine]
        shown = f"{rates[engine] * 100:.1f}%" if rates[engine] is not None else "-"
        print(f"   {engine:10} WER {shown}  English kept {kept}/{total}")
    verdict = "not enough clips"
    if scored >= args.min_clips and rates["whisper"]:
        drop = 1 - rates["elevenlabs"] / rates["whisper"]
        verdict = f"{'PASS' if drop >= args.min_drop else 'FAIL'} (ElevenLabs {drop * 100:+.0f}% fewer errors)"
    print(f"   scored clips: {scored} (gate needs {args.min_clips})")
    print(f"   Gate E1: {verdict}")
    if args.blind:
        with open(args.blind, "w", encoding="utf-8") as f:
            f.write("# Which text is closer to what was said?\n\nWrite A or B (or =) after each clip.\n")
            for row in record:
                if "a" not in row:
                    continue
                b = "elevenlabs" if row["a"] == "whisper" else "whisper"
                f.write(f"\n## {os.path.basename(row['clip'])}\n\nBetter: \n\n")
                f.write(f"**A**\n\n{row[row['a']]}\n\n**B**\n\n{row[b]}\n")
        print(f"   blind pairs: {args.blind}")
    if args.json:
        with open(args.json, "w", encoding="utf-8") as f:
            json.dump({"clips": record, "totals": totals, "rates": rates, "verdict": verdict}, f,
                      ensure_ascii=False, indent=2)


if __name__ == "__main__":
    main()
