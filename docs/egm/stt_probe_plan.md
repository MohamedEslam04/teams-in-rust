# Whisper probe: plan

> **BLUF:** Before any product code, we measure on the user's own machine whether Whisper turns
> their real voice messages (Egyptian Arabic with English software terms) into usable text, and
> how fast. The audio, the transcripts and the reference texts stay on this machine. Only the
> numbers go into this file and the design.

Source: [concepts_brief.md](concepts_brief.md), section "Nobody has measured the main risk".

## Data

151 voice messages are already in IronTeams' media cache
(`~/.cache/ironteams/accounts/default/media/*.m4a`): AAC, mono, 44.1 kHz, 59 minutes in total.

| Length | Count |
|---|---|
| Up to 6 s | 11 |
| 6 to 45 s | 124 |
| 45 to 80 s | 16 |
| Over 80 s | 0 |

## Acceptance criteria

1. **Sample.** A sample of 30 messages: all 11 short ones, 13 of 6 to 45 s and 6 of 45 to 80 s.
   It also has 3 clips of silence or room noise that the user records. The sample list goes into
   a working folder outside the repository: `~/.local/share/ironteams-stt-probe/`.
2. **Audio format.** Each clip is converted with `ffmpeg` to 16 kHz mono WAV, in the same working
   folder.
3. **Engine.** The engine is whisper.cpp's `whisper-cli` v1.9.6 (commit `96ec4d98`), built in CI
   as a downloadable artifact: CPU only, AVX2, no OpenMP, statically linked against ggml
   (workflow `whisper-cli.yml` on branch `ci/whisper-cli-probe`, binary SHA-256 `4225803e…`).
   The Nobara `whisper-cpp` package was dropped: its 35 MiB download size covers the package
   alone, and installing it pulls in AMD ROCm and PyTorch dependencies, more than 1.9 GB. The
   project is never built locally.
4. **Models.** Each pinned model is downloaded once, with SHA-256 checked:
   - `base`
   - `small`
   - `medium` q5_0
   - `large-v3-turbo` q5_0
   - `large-v3-turbo` q8_0

   Together about 2.7 GB, in `~/.local/share/ironteams-stt-probe/models/`.
5. **Settings.** Each model runs on every clip with these settings:
   - language forced to `ar`, or auto-detect;
   - an initial prompt of about 30 English software terms, or none.

   For each run it records the text, the time taken and the real-time factor. The CPU runs use
   6 threads, so the machine stays usable.
6. **References.** The user writes a reference text for each of the 30 messages: Arabic in Arabic
   script, English terms in Latin script. To save time, the file starts from the best model's
   output and the user corrects it; this bias is noted in the results.
7. **Script.** One script computes the numbers. It prints numbers only, never transcript text:
   - character error rate after Arabic folding (the same folding as `store/src/fts.rs`);
   - how many of the English terms appear, in either script;
   - hallucinations on the silent clips;
   - the real-time factor.
8. **Usability rating.** The user rates each message "usable" or "not usable" for the best two
   settings.
9. **Results.** The results table, with numbers only, goes into this file. The decision follows
   the pass mark: median character error rate of at most 25% **and** at least 80% of messages
   usable.

## Privacy

- Nothing from the working folder is committed or uploaded.
- The assistant reads only the script's numbers, not the transcripts or the references. The
  transcripts are coworkers' speech, so they stay on the machine.

## Non-goals

- Product code.
- A full GPU (Vulkan) run. Only a spot check on 3 messages was done, see Results.
- Teams' own `transcript_info` check. That is a separate 30-minute check with a live voice
  message.

## Results (2026-11-30)

Machine: i5-12450HX (12 threads, AVX2), 15 GB RAM, RTX 2050 4 GB. Sample: 30 voice messages,
11.1 minutes. Silence: 3 synthetic clips of 10 s (digital silence, pink noise, brown noise).

**How accuracy was measured.** The user did not correct the references by hand. They read the
`large-v3-turbo-q8_0` output (language `ar`, beam search, no prompt) and rated it about 92%
correct: some words are dropped and some are spelled poorly, but long messages come out nearly
whole. That output is the reference below, so the "difference" column measures how far a setting
drifts from q8, not true accuracy. Text is compared after the `fts.rs` folding, without spaces.

**User decision during the probe:** transcribe only when the user clicks, never in the
background, so the laptop is not loaded. On-click waiting time is therefore the deciding number.

### Settings for a click

Greedy decoding, audio context sized to the message, language `ar`, no prompt, CPU, 8 threads.

| Model | Difference from q8 (median) | English terms kept | Wait, up to 6 s | Wait, 6–45 s | Wait, 45–80 s | Seconds per 30 s of audio |
|---|---|---|---|---|---|---|
| `large-v3-turbo` q8_0 | 13% | 7 of 9 | 3.0 s | 9.4 s | 31.5 s | 15.4 |
| `medium` q5_0 | 41% | 1 of 9 | 2.9 s | 10.4 s | 37.3 s | 16.4 |
| `small` | 42% | 1 of 9 | 0.9 s | 3.6 s | 9.9 s | 5.2 |
| `large-v3-turbo` q8_0, 12 threads | 13% | 7 of 9 | 10.4 s | 50.3 s | 120 s | 66.6 |

### Other findings

- **Language.** Forcing `ar` and auto-detect gave identical text with q8. `base` with
  auto-detect took 2 of 30 messages for Hungarian.
- **Prompt.** An initial prompt of 30 English software terms changed 13% of the q8 text and kept
  fewer English terms (6 of 9 against 9 of 9). No prompt.
- **`large-v3-turbo` q5_0** stayed close to q8 (7% difference) but was slower on this CPU (1.5×
  the audio length against about 1×).
- **`base`** differs by 49% and kept no English terms.
- **Silence.** Every model tested (`base`, turbo q5_0, turbo q8_0) produced text on all 3 silent
  clips.
- **Confidence.** For the q8 click settings, the mean token probability and the difference from q8
  move together (Spearman ρ = −0.67): lower confidence goes with more error.
- **GPU.** Vulkan on the RTX 2050 (`-dev 1`; device 0 is the Intel iGPU, which is slower than the
  CPU) encodes about twice as fast as the CPU on long messages and gives no gain on short ones.
  Measured on 3 messages only.
- **Audio context sized to the message** cut a 5 s message from 14 s to 3.5 s. On 2 messages its
  text differed from the full 30 s window by 5–18%.
- **Time to first text** was not measured: `whisper-cli` buffers its output when piped, so the
  first line arrives with the last.

### Decision

The probe passes on the user's own rating (about 92%), not on a measured error rate. It points the
design to:

1. `large-v3-turbo` q8_0 is the only model of acceptable quality for Egyptian Arabic with English
   terms. `small` and `medium` are not good enough.
2. Language fixed to `ar`, no prompt, greedy decoding, audio context sized to the message, 8
   threads.
3. A silence check (VAD) before Whisper is required.
4. Show text segment by segment as it is produced, and use the GPU through Vulkan when there is
   one, since a typical 30 s message still takes about 15 s on the CPU.
5. The low-accuracy warning can use token confidence; the threshold is set in the design.

## Gate D8 results (2026-11-30)

The shipped pipeline: the CI-built `ironteams-whisper` 1.9.6-1 (Linux x86_64 CPU build from the
slice 1 PR run), `large-v3-turbo` q8_0, Silero VAD v6.2.0, chunks of 10–15 s cut at silences, audio
context sized per chunk (capped at 1500), language `ar`, greedy decoding, 8 threads, `nice 10`. Same
machine and the same 30 clips and 3 silent clips as above, plus the 4 D7 messages that have Teams'
own transcript. Beam search (5) ran on a spot check of 8 clips plus the 4 D7 messages.

| Setting | Wait, up to 6 s | Wait, 6–45 s | Wait, 45–80 s | First text, 45–80 s | Seconds per 30 s | Silent clips with text | English terms kept |
|---|---|---|---|---|---|---|---|
| Greedy (ships) | 2.8 s | 8.3 s | 28.1 s | 7.1 s | 14.4 | 0 of 3 | 8 of 9 |
| Beam 5 (spot check) | 3.8 s | 12.0 s | 32.3 s | 8.9 s | 16.4 | not run | 2 of 3 |

- **Usability (the gate).** The author rated all 30 clips with the greedy text: 30 of 30 usable
  (pass mark 80%). **Gate D8 passes.**
- **Difference from the probe reference** (the earlier q8 beam, full window, no VAD output):
  median 24% for greedy, 20% for beam. This measures drift from the old output, not accuracy; the
  usability rating is the deciding number.
- **Chunking fixed dropped text.** On D7 message 1 (45 s), `whisper-cli` greedy produced 153 Arabic
  characters; the helper produces 420 Arabic and 31 Latin characters (Teams: 416 Arabic, 0 Latin).
- **Silence.** VAD removed the hallucinations: no segment on any of the 3 silent clips.
- **Beam** is about 30% slower and not clearly better, so release 1 keeps greedy. `MEAN_P_WARN`
  gets its starting value in slice 7.
