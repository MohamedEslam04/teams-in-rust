# Designs

| Design | Date | Author | Components | Description |
| --- | --- | --- | --- | --- |
| [Composer: images between the lines](composer-inline-images.md) | 2026-11 | Mohamed Eslam | ironteams (composer) | Images placed between text paragraphs in one message. |
| [MCP attachments and transcripts](mcp-attachments-and-transcripts.md) | 2026-11-28 | Mohamed Eslam | mcp | `read_attachment` for images, files and voice, and transcripts for AI apps. |
| [On-device speech-to-text with Whisper](speech-to-text.md) | 2026-11-30 | Mohamed Eslam | stt (new crate), tools/whisper-helper (new), ironteams (backend speech, pinned_download, ffmpeg_tool, voice row, settings), mcp (gateway, read), teams-proto (voice), session (paths), diag, .github/workflows | Voice-message transcripts on click: a pinned whisper.cpp helper (CPU, Vulkan, Metal) with VAD chunking and `large-v3-turbo` q8_0, Teams' own transcript as an instant preview, per-message warning and rule-based marks, per-account transcripts file read by MCP; ten PRs for release 1. Search, backfill and dictation get their own designs. |
| [ElevenLabs as a second speech-to-text engine](elevenlabs-stt.md) | 2026-12-02 | Mohamed Eslam | stt (db v2: engine column), ironteams (backend cloud_stt (new), speech, dictation, speech_install, voice row, settings), session (key in keyring), appearance (prefs), diag (redaction), mcp (label) | ElevenLabs Scribe with the user's own key for Transcribe and dictation, one setting for both, visible fallback to Whisper with its reason, the engine stored with each transcript; four PRs. |
