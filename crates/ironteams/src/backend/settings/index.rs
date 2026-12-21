// ---------------------------------------------------------------------------------------------
// Find in Settings.

pub const PAGES: [(&str, &str); 15] = [
    ("general", "General"),
    ("chats", "Chats and channels"),
    ("accounts", "Accounts and orgs"),
    ("privacy", "Privacy"),
    ("notifications", "Notifications and activity"),
    ("appearance", "Appearance"),
    ("accessibility", "Accessibility"),
    ("shortcuts", "Keyboard shortcuts"),
    ("devices", "Devices"),
    ("calls", "Calls"),
    ("files", "Files and links"),
    ("storage", "Storage"),
    ("speech", "Speech to text"),
    ("permissions", "App permissions"),
    ("about", "About"),
];

pub fn page_title(key: &str) -> &'static str {
    PAGES
        .iter()
        .find(|(k, _)| *k == key)
        .map(|(_, t)| *t)
        .unwrap_or("Settings")
}

/// Every setting by page, with extra words people search for.
pub(super) const INDEX: &[(&str, &str, &str)] = &[
    ("general", "App language", "locale arabic english"),
    (
        "notifications",
        "Turn on quiet hours",
        "quiet hours schedule night do not disturb silent",
    ),
    (
        "notifications",
        "Focus mode",
        "focus concentrate do not disturb mute banners",
    ),
    (
        "notifications",
        "Keyword alerts",
        "keyword word phrase alert notify",
    ),
    (
        "general",
        "When IronTeams starts, open",
        "start startup launch opening page home activity chat teams calendar where i left off last",
    ),
    ("general", "Date format", "day month year"),
    ("general", "Time format", "clock 12 24 hour"),
    ("general", "Time zone", "timezone region"),
    (
        "chats",
        "When I open a chat take me to",
        "newest last read first unread divider open",
    ),
    (
        "chats",
        "Press Enter to send",
        "enter send new line composer return",
    ),
    ("chats", "Read receipts", "seen read"),
    (
        "chats",
        "Hide that I read messages when I'm not Available",
        "seen read receipts away busy status privacy",
    ),
    ("chats", "Link previews", "url cards preview website"),
    (
        "chats",
        "Show message previews",
        "chat list preview line compact one line customize view",
    ),
    (
        "chats",
        "Chat list rows",
        "chat list compact comfortable dense small one line height customize view",
    ),
    (
        "chats",
        "When I jump to a chat with something new",
        "catch up unread jump notification toast click list marked seen read receipt",
    ),
    (
        "chats",
        "Show time stamps",
        "chat list time timestamp customize view",
    ),
    (
        "chats",
        "Chats and channels together",
        "chat list combine merge channels customize view",
    ),
    (
        "chats",
        "New section",
        "chat list sections group folder customize view",
    ),
    (
        "chats",
        "Quick reactions",
        "reaction react emoji hover like heart laugh favourite reset",
    ),
    (
        "chats",
        "Mouse wheel speed",
        "scroll scrolling wheel mouse fast slow faster speed",
    ),
    (
        "chats",
        "Snippets",
        "quick replies saved reply template slash canned",
    ),
    ("general", "Translation", "translate"),
    (
        "general",
        "Check spelling",
        "spell spelling dictionary typo",
    ),
    (
        "general",
        "Spell check languages",
        "spell spelling dictionary hunspell language languages add remove",
    ),
    (
        "general",
        "Ask me to confirm when I leave a meeting",
        "leave meeting confirm hang up end call ask",
    ),
    (
        "general",
        "Prayer times",
        "prayer salah salat adhan azan athan fajr dhuhr asr maghrib isha pray be right back status city cairo الصلاة صلاة اذان أذان الفجر الظهر العصر المغرب العشاء",
    ),
    (
        "general",
        "Use Enter or Spacebar to show content",
        "keyboard arrow keys enter space select open chat list activity",
    ),
    (
        "general",
        "Start IronTeams when I sign in",
        "autostart login startup boot",
    ),
    (
        "general",
        "Graphics",
        "renderer cpu gpu graphics card memory smooth performance femtovg software",
    ),
    ("general", "Open in the background", "minimized hidden tray"),
    (
        "general",
        "Keep running when I close the window",
        "tray close",
    ),
    (
        "accounts",
        "Accounts and orgs",
        "sign in switch account tenant org organization guest window",
    ),
    ("privacy", "Read receipts", "seen read"),
    (
        "privacy",
        "Block calls from people outside my contacts",
        "calls",
    ),
    (
        "privacy",
        "Block people outside my contacts from adding me to group chats",
        "group",
    ),
    ("privacy", "Surveys", "feedback"),
    ("privacy", "Blocked contacts", "block unblock"),
    ("privacy", "Priority access", "do not disturb dnd vip"),
    ("privacy", "Diagnostic data", "telemetry"),
    (
        "privacy",
        "Send crash reports",
        "crash freeze hang not responding telemetry diagnostic data privacy report send issue tracker",
    ),
    (
        "privacy",
        "Send problem reports",
        "problem report bug api change telemetry diagnostic data send issue tracker",
    ),
    (
        "privacy",
        "Reports sent",
        "problem crash report sent history what was sent see",
    ),
    (
        "notifications",
        "Pause notifications",
        "mute quiet do not disturb hour tomorrow duration",
    ),
    ("notifications", "Test notification", "banner toast"),
    ("notifications", "Chat messages", "notification banner feed"),
    ("notifications", "@mentions", "mention notification"),
    ("notifications", "Likes and reactions", "notification"),
    ("notifications", "Replies", "notification"),
    ("notifications", "Meeting started", "notification"),
    (
        "appearance",
        "Look",
        "style preset classic calm shape corners spacing layout الشكل كلاسيكي هادئ",
    ),
    (
        "appearance",
        "Customize",
        "look style corners edges lines spacing motion animations tidy sizes save as my own custom \
         rename delete messages message style bubble bubbles flat dense lines compact slack irc \
         تخصيص الزوايا الحواف المسافات الحركة توحيد المقاسات احفظه باسمي الرسائل شكل الرسائل \
         فقاعات مسطحة سطور متقاربة \
         layout app bar side top icons app names labels الترتيب شريط التطبيقات جنب فوق أيقونات",
    ),
    (
        "appearance",
        "List width",
        "look style customize chat list sidebar width narrow medium wide عرض القائمة ضيق متوسط عريض",
    ),
    (
        "appearance",
        "Header",
        "look style customize chat header height tall slim رأس الشات عالي رفيع",
    ),
    (
        "appearance",
        "Message box",
        "look style customize composer bar floating card shadow خانة الرسالة شريط عايمة",
    ),
    (
        "appearance",
        "Chat list",
        "look style customize layout chat list rows lines cards قائمة الشات الترتيب سطور كروت",
    ),
    (
        "appearance",
        "Back to default",
        "look style classic reset look default رجوع للافتراضي إعادة ضبط الشكل",
    ),
    (
        "appearance",
        "Copy look",
        "look style share line send clipboard انسخ الشكل مشاركة",
    ),
    (
        "appearance",
        "Import look",
        "look style share line paste chip preview استيراد شكل",
    ),
    ("appearance", "Theme", "dark light mode system colour color"),
    ("appearance", "Accent colour", "color"),
    ("appearance", "Show avatars", "photo picture profile hide"),
    (
        "appearance",
        "Show time stamps",
        "timestamp time clock hide message",
    ),
    (
        "appearance",
        "Show reactions",
        "reaction emoji like hide message",
    ),
    ("appearance", "Font size", "text zoom scale bigger smaller"),
    (
        "appearance",
        "Code font",
        "monospace typeface family code block",
    ),
    ("appearance", "Interface font", "typeface family text"),
    ("appearance", "Skin tone", "emoji"),
    (
        "appearance",
        "Auto collapse app bar",
        "rail sidebar narrow icons",
    ),
    ("accessibility", "High contrast", "contrast"),
    (
        "accessibility",
        "Animations",
        "animation motion reduce battery",
    ),
    ("accessibility", "Larger text", "font size bigger"),
    (
        "accessibility",
        "Always show captions",
        "captions subtitles",
    ),
    ("accessibility", "Identify me in captions", "captions"),
    ("accessibility", "Filter profanity in captions", "captions"),
    ("accessibility", "Play a sound when I am muted", "mute"),
    ("accessibility", "Single-pointer controls", "gesture"),
    ("accessibility", "TTY mode", "telephone"),
    ("accessibility", "Sign language mode", "interpreter"),
    (
        "shortcuts",
        "Change a keyboard shortcut",
        "hotkey keys rebind remap customize binding chord combination key",
    ),
    (
        "shortcuts",
        "Reset all shortcuts",
        "default restore keys hotkey",
    ),
    ("devices", "Speaker", "audio output sound headphones"),
    ("devices", "Microphone", "audio input mic"),
    ("devices", "Camera", "video webcam"),
    ("devices", "Play test sound", "audio"),
    (
        "devices",
        "Noise suppression",
        "background noise auto high low off denoise rnnoise",
    ),
    (
        "devices",
        "Ask about call quality after calls",
        "calls survey feedback rating",
    ),
    (
        "devices",
        "Make a test call",
        "echo test call microphone speaker check audio",
    ),
    ("calls", "Ringtone", "incoming call sound ring custom file"),
    (
        "calls",
        "Keyboard shortcut to unmute",
        "push to talk hold ctrl space unmute mute",
    ),
    (
        "notifications",
        "Message sound",
        "notification sound new message pop ding custom file play teams original download",
    ),
    (
        "calls",
        "When I get a call",
        "call forwarding forward calls redirect voicemail delegates call group",
    ),
    (
        "calls",
        "Also ring",
        "simultaneous ring also ring person number delegates call group",
    ),
    (
        "calls",
        "If unanswered",
        "unanswered calls redirect voicemail ring for ring time seconds",
    ),
    (
        "calls",
        "Add to the call group",
        "call group members ring order everyone at once in order",
    ),
    (
        "calls",
        "Add a delegate",
        "delegates delegation make calls take calls assistant",
    ),
    (
        "calls",
        "When a call goes to voicemail",
        "voicemail answer rule transfer decline greeting",
    ),
    ("calls", "Greeting language", "voicemail greeting language"),
    (
        "calls",
        "Greeting",
        "voicemail greeting text to speech default custom",
    ),
    (
        "calls",
        "Out-of-office greeting",
        "voicemail out of office away automatic replies greeting",
    ),
    (
        "files",
        "Open files in",
        "office word excel powerpoint pdf pictures documents preview viewer desktop browser",
    ),
    ("files", "Links", "browser url"),
    (
        "storage",
        "Media cache limit",
        "storage disk space size maximum pictures voice video downloads",
    ),
    (
        "storage",
        "Clear media cache",
        "storage disk space free up delete pictures voice video downloads",
    ),
    (
        "storage",
        "Delete old update backups",
        "storage disk space free up update backup version",
    ),
    (
        "storage",
        "Clear all cached data",
        "storage disk space free up delete messages cache database reset",
    ),
    (
        "speech",
        "Engine",
        "transcribe whisper elevenlabs eleven labs cloud speech voice text engine",
    ),
    (
        "speech",
        "ElevenLabs key",
        "transcribe elevenlabs eleven labs api key save remove cloud speech voice text",
    ),
    (
        "speech",
        "Download",
        "transcribe whisper speech voice text model install set up",
    ),
    (
        "speech",
        "Remove speech to text",
        "transcribe whisper speech voice model uninstall delete disk space",
    ),
    (
        "speech",
        "Dictation in the message box",
        "transcribe whisper speech voice dictate dictation speak type microphone",
    ),
    (
        "speech",
        "Run the speed test again",
        "transcribe whisper speech voice speed test fast slow gpu",
    ),
    (
        "speech",
        "Delete transcripts",
        "transcribe whisper speech voice transcripts text delete",
    ),
    (
        "permissions",
        "App permissions",
        "camera location notifications midi media",
    ),
    ("about", "Report a problem", "bug logs diagnostics"),
    (
        "about",
        "Updates",
        "update upgrade new version release download install check",
    ),
    (
        "about",
        "Get beta updates",
        "update beta pre-release preview",
    ),
    ("about", "Version", "about"),
];

/// A "Find in Settings" hit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    pub page: &'static str,
    pub page_title: &'static str,
    pub label: &'static str,
}

/// Settings whose label, page or keywords contain every word of `query` (case-insensitive).
pub fn find(query: &str) -> Vec<Found> {
    let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
    if words.is_empty() {
        return Vec::new();
    }
    INDEX
        .iter()
        .filter(|(page, label, keys)| {
            let hay = format!("{label} {} {keys}", page_title(page)).to_lowercase();
            words.iter().all(|w| hay.contains(w.as_str()))
        })
        .map(|(page, label, _)| Found {
            page,
            page_title: page_title(page),
            label,
        })
        .collect()
}

// ---------------------------------------------------------------------------------------------
// Devices.

/// The device lists the Devices page shows.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DeviceLists {
    pub inputs: Vec<devices::AudioDevice>,
    pub outputs: Vec<devices::AudioDevice>,
    pub cameras: Vec<devices::Camera>,
    pub error: Option<String>,
}

/// A device row: `(id, name)`.
pub type DeviceRow = (String, String);

/// Hides raw ALSA entries (`alsa:hw:…`, `alsa:front:…`) unless `all`, but always keeps the chosen
/// one. Plain names (`alsa:default`, `alsa:pipewire`) and non-ALSA ids stay.
pub fn audio_rows(
    list: &[devices::AudioDevice],
    all: bool,
    chosen: Option<&str>,
) -> Vec<DeviceRow> {
    list.iter()
        .filter(|d| {
            all || Some(d.id.as_str()) == chosen
                || d.id
                    .strip_prefix("alsa:")
                    .is_none_or(|rest| !rest.contains(':'))
        })
        .map(|d| {
            let name = if d.is_default {
                format!("{} (default)", d.name)
            } else {
                d.name.clone()
            };
            (d.id.clone(), name)
        })
        .collect()
}

pub fn camera_rows(list: &[devices::Camera]) -> Vec<DeviceRow> {
    list.iter().map(|c| (c.id(), c.name.clone())).collect()
}
