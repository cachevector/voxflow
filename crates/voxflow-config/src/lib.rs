use directories::ProjectDirs;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum ConfigError {
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("json error: {0}")]
    Json(#[from] serde_json::Error),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum QualityMode {
    #[default]
    Hybrid,
    Economy,
    Balanced,
    Accurate,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum DictationMode {
    #[default]
    PushToTalk,
    Toggle,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HotkeyConfig {
    pub key_code: u16,
    pub modifiers: u32,
    pub label: String,
}

impl Default for HotkeyConfig {
    fn default() -> Self {
        Self {
            key_code: 0,
            modifiers: 0,
            label: "Option+Ctrl".into(),
        }
    }
}

/// Which kind of OpenAI-API-compatible endpoint a `ProviderConfig` targets.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ProviderKind {
    #[default]
    OpenAi,
    Groq,
    CustomEndpoint,
}

impl ProviderKind {
    /// Default base URL for known cloud providers. `CustomEndpoint` has no
    /// default — the user must supply one.
    pub fn default_base_url(self) -> Option<&'static str> {
        match self {
            ProviderKind::OpenAi => Some("https://api.openai.com/v1"),
            ProviderKind::Groq => Some("https://api.groq.com/openai/v1"),
            ProviderKind::CustomEndpoint => None,
        }
    }
}

/// Config for a single OpenAI-compatible call target (transcription or rewrite).
/// The actual secret lives in the OS keychain, looked up by `api_key_ref` via
/// `voxflow-secrets` — never stored here in plaintext.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ProviderConfig {
    pub kind: ProviderKind,
    /// Required for `CustomEndpoint`; overrides the default for known providers if set.
    pub base_url: Option<String>,
    pub model: String,
    /// Optional higher-accuracy model used when the router picks the accurate tier.
    pub accurate_model: Option<String>,
    /// Keyring lookup key (e.g. "transcription", "rewrite"), not the secret itself.
    pub api_key_ref: Option<String>,
}

impl ProviderConfig {
    pub fn resolved_base_url(&self) -> String {
        self.base_url
            .clone()
            .or_else(|| self.kind.default_base_url().map(str::to_string))
            .unwrap_or_default()
    }

    pub fn default_transcription() -> Self {
        Self {
            kind: ProviderKind::OpenAi,
            base_url: None,
            model: "gpt-4o-mini-transcribe".into(),
            accurate_model: Some("gpt-4o-transcribe".into()),
            api_key_ref: Some("transcription".into()),
        }
    }

    pub fn default_rewrite() -> Self {
        Self {
            kind: ProviderKind::Groq,
            base_url: None,
            model: "llama-3.1-8b-instant".into(),
            accurate_model: None,
            api_key_ref: Some("rewrite".into()),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CostControlConfig {
    pub monthly_minute_cap: Option<f32>,
    pub monthly_spend_cap_usd: Option<f32>,
    pub warn_at_percent: Vec<u8>,
    pub auto_downgrade_after_cap: bool,
}

impl Default for CostControlConfig {
    fn default() -> Self {
        Self {
            monthly_minute_cap: None,
            monthly_spend_cap_usd: Some(5.0),
            warn_at_percent: vec![50, 80, 100],
            auto_downgrade_after_cap: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PrivacyConfig {
    pub save_history: bool,
    pub auto_delete_days: Option<u32>,
    pub never_save_audio: bool,
    /// Opt-in macOS feature: inspect only a just-inserted accessible text range
    /// for a short time to offer a vocabulary correction.
    #[serde(default)]
    pub learn_from_manual_edits: bool,
    pub sensitive_app_blocklist: Vec<String>,
}

impl Default for PrivacyConfig {
    fn default() -> Self {
        Self {
            save_history: false,
            auto_delete_days: Some(30),
            never_save_audio: true,
            learn_from_manual_edits: false,
            sensitive_app_blocklist: vec![
                "com.1password.1password".into(),
                "com.apple.keychainaccess".into(),
                "com.bitwarden.desktop".into(),
                "com.lastpass.LastPass".into(),
                "com.dashlane.dashlane".into(),
                "com.enpass.osx".into(),
            ],
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppProfile {
    pub app_id: String,
    pub name: String,
    pub output_mode: OutputMode,
    pub disable_cloud: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum OutputMode {
    #[default]
    Balanced,
    PlainText,
    Markdown,
    Email,
    Casual,
    TerminalSafe,
    CodePreserve,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum RewritePolicy {
    Off,
    #[default]
    Adaptive,
    Always,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum TranscriptionEnginePreference {
    #[default]
    Automatic,
    Apple,
    Whisper,
    #[serde(rename = "whisperkit")]
    WhisperKit,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Snippet {
    pub trigger: String,
    pub expansion: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DictionaryEntry {
    pub term: String,
    pub replacement: Option<String>,
}

/// A vocabulary suggestion the user declined after correcting a history item.
/// Keeping these locally prevents the same correction from becoming a repeated
/// interruption while still allowing a new spelling to be suggested later.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VocabularySuggestionDismissal {
    pub term: String,
    pub replacement: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LicenseInfo {
    pub key: Option<String>,
    pub tier: LicenseTier,
    pub validated_at: Option<String>,
}

impl Default for LicenseInfo {
    fn default() -> Self {
        Self {
            key: None,
            tier: LicenseTier::Free,
            validated_at: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum LicenseTier {
    #[default]
    Free,
    Pro,
    Beta,
}

/// Grammar-only prompt shipped before technical-term repair. `load_settings`
/// upgrades saved copies to `DEFAULT_REWRITE_PROMPT`.
pub const LEGACY_REWRITE_PROMPT: &str = "You clean up dictated speech. Remove filler words and false starts (um, uh, hmm, er). Fix grammar, punctuation, and capitalization. Do NOT change meaning, add content, or rephrase for style. Return ONLY the corrected text with no quotes or markdown.";

/// Default Groq cleanup prompt: grammar, fillers, and technical-term repair.
pub const DEFAULT_REWRITE_PROMPT: &str = "You clean up dictated speech from a software engineer. Remove filler words and false starts (um, uh, hmm, er). Fix grammar, punctuation, and capitalization. Repair technical terms that speech-to-text commonly splits or misspells (product names, APIs, frameworks, CLI tools, compound words such as handoff or LeetCode). Do NOT add content, invent facts, or rephrase for style. Return ONLY the corrected text with no quotes or markdown.";

/// Local Whisper model used when no qualified release selection names one.
pub const DEFAULT_WHISPER_MODEL: &str = "small.en";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SpeechConfig {
    pub engine: TranscriptionEnginePreference,
    /// `system` selects a supported English locale matching the OS, then en-US.
    pub preferred_locale: String,
    /// GGML fallback model id without prefix.
    pub fallback_model_id: String,
    #[serde(default)]
    pub example_sentence: String,
    #[serde(default = "default_whisperkit_model")]
    pub whisperkit_model_id: String,
    pub prewarm_on_launch: bool,
    /// Incremented after the macOS 26 speech assets and Whisper fallback are prepared.
    #[serde(default)]
    pub preparation_version: u32,
}

fn default_whisperkit_model() -> String {
    "openai_whisper-large-v3-v20240930_turbo".into()
}

#[derive(Deserialize)]
struct ProductionSpeechDefaults {
    qualified: bool,
    engine: TranscriptionEnginePreference,
    model: String,
    locale: String,
}

impl Default for SpeechConfig {
    fn default() -> Self {
        let selected: ProductionSpeechDefaults =
            serde_json::from_str(include_str!("../../../release/engine.json"))
                .expect("valid checked-in production engine selection");
        let engine = if selected.qualified {
            selected.engine
        } else {
            TranscriptionEnginePreference::Automatic
        };
        Self {
            engine,
            preferred_locale: selected.locale,
            fallback_model_id: if selected.qualified
                && engine == TranscriptionEnginePreference::Whisper
            {
                selected.model.clone()
            } else {
                // small.en matched turbo's accuracy on dictation-length clips at
                // a quarter of the latency: whisper.cpp encodes a fixed 30 s
                // window, so turbo costs ~1 s even for a one-word utterance.
                DEFAULT_WHISPER_MODEL.into()
            },
            example_sentence: String::new(),
            whisperkit_model_id: if selected.qualified
                && engine == TranscriptionEnginePreference::WhisperKit
            {
                selected.model
            } else {
                default_whisperkit_model()
            },
            prewarm_on_launch: true,
            preparation_version: 0,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Settings {
    pub schema_version: u32,
    #[serde(skip_serializing, default)]
    pub quality_mode: QualityMode,
    pub dictation_mode: DictationMode,
    pub hotkey: HotkeyConfig,
    pub microphone_device: Option<String>,
    #[serde(default)]
    pub speech: SpeechConfig,
    #[serde(skip_serializing, default)]
    pub transcription_provider: ProviderConfig,
    #[serde(skip_serializing, default)]
    pub rewrite_provider: ProviderConfig,
    #[serde(default)]
    #[serde(skip_serializing)]
    pub rewrite_policy: RewritePolicy,
    #[serde(skip_serializing, default)]
    pub rewrite_prompt: String,
    pub session_cap_seconds: u32,
    pub clipboard_restore: bool,
    pub launch_at_login: bool,
    pub bar_position: BarPosition,
    #[serde(skip_serializing, default)]
    pub cost_control: CostControlConfig,
    pub privacy: PrivacyConfig,
    #[serde(skip_serializing, default)]
    pub crash_reporting_opt_in: bool,
    #[serde(skip_serializing, default)]
    pub analytics_opt_in: bool,
    pub onboarding_complete: bool,
    #[serde(skip_serializing, default)]
    pub license: LicenseInfo,
    pub app_profiles: Vec<AppProfile>,
    pub snippets: Vec<Snippet>,
    pub dictionary: Vec<DictionaryEntry>,
    #[serde(default)]
    pub vocabulary_suggestion_dismissals: Vec<VocabularySuggestionDismissal>,
    #[serde(skip_serializing, default)]
    pub rewrite_commands: Vec<RewriteCommand>,
    #[serde(skip_serializing, default)]
    pub history_limit_free: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RewriteCommand {
    pub name: String,
    pub prompt: String,
    pub hotkey_suffix: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum BarPosition {
    #[default]
    BottomCenter,
    BottomRight,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            schema_version: 8,
            quality_mode: QualityMode::Hybrid,
            dictation_mode: DictationMode::PushToTalk,
            hotkey: HotkeyConfig::default(),
            microphone_device: None,
            speech: SpeechConfig::default(),
            transcription_provider: ProviderConfig::default_transcription(),
            rewrite_provider: ProviderConfig::default_rewrite(),
            rewrite_policy: RewritePolicy::Off,
            rewrite_prompt: DEFAULT_REWRITE_PROMPT.into(),
            session_cap_seconds: 120,
            clipboard_restore: true,
            launch_at_login: true,
            bar_position: BarPosition::default(),
            cost_control: CostControlConfig::default(),
            privacy: PrivacyConfig::default(),
            crash_reporting_opt_in: false,
            analytics_opt_in: false,
            onboarding_complete: false,
            license: LicenseInfo::default(),
            app_profiles: default_app_profiles(),
            snippets: Vec::new(),
            dictionary: Vec::new(),
            vocabulary_suggestion_dismissals: Vec::new(),
            rewrite_commands: Vec::new(),
            history_limit_free: 50,
        }
    }
}

fn default_app_profiles() -> Vec<AppProfile> {
    vec![
        AppProfile {
            app_id: "com.todesktop.230313mzl4w4u92".into(),
            name: "Cursor".into(),
            output_mode: OutputMode::CodePreserve,
            disable_cloud: false,
        },
        AppProfile {
            app_id: "com.microsoft.VSCode".into(),
            name: "VS Code".into(),
            output_mode: OutputMode::CodePreserve,
            disable_cloud: false,
        },
        AppProfile {
            app_id: "com.apple.Terminal".into(),
            name: "Terminal".into(),
            output_mode: OutputMode::TerminalSafe,
            disable_cloud: false,
        },
        AppProfile {
            app_id: "com.tinyspeck.slackmacgap".into(),
            name: "Slack".into(),
            output_mode: OutputMode::Casual,
            disable_cloud: false,
        },
    ]
}

impl Settings {
    pub fn max_history_entries(&self) -> u32 {
        u32::MAX
    }
}

pub fn config_dir() -> Option<PathBuf> {
    ProjectDirs::from("com", "maskedsyntax", "VoxFlow").map(|d| d.config_dir().to_path_buf())
}

pub fn data_dir() -> Option<PathBuf> {
    ProjectDirs::from("com", "maskedsyntax", "VoxFlow").map(|d| d.data_dir().to_path_buf())
}

pub fn settings_path() -> Option<PathBuf> {
    config_dir().map(|d| d.join("settings.json"))
}

/// Reads the legacy plaintext key (if a pre-v2 settings.json is still on disk)
/// so callers can migrate it into the keychain before the first save overwrites it.
pub fn legacy_plaintext_openai_key() -> Option<String> {
    let path = settings_path()?;
    let data = fs::read_to_string(path).ok()?;
    let value: serde_json::Value = serde_json::from_str(&data).ok()?;
    value
        .get("openai_api_key")
        .and_then(|v| v.as_str())
        .filter(|s| !s.trim().is_empty())
        .map(str::to_string)
}

pub fn load_settings() -> Result<Settings, ConfigError> {
    let Some(path) = settings_path() else {
        return Ok(Settings::default());
    };

    if !path.exists() {
        return Ok(Settings::default());
    }

    let data = fs::read_to_string(&path)?;
    let mut value: serde_json::Value = match serde_json::from_str(&data) {
        Ok(value) => value,
        Err(original) => {
            let backup = fs::read_to_string(path.with_extension("json.bak"))?;
            serde_json::from_str(&backup).map_err(|_| ConfigError::Json(original))?
        }
    };
    migrate_settings_json(&mut value);
    let settings: Settings = serde_json::from_value(value)?;
    Ok(migrate_settings(settings))
}

fn migrate_settings_json(value: &mut serde_json::Value) {
    let Some(object) = value.as_object_mut() else {
        return;
    };

    if !object.contains_key("rewrite_policy") {
        let enabled = object
            .remove("rewrite_enabled")
            .and_then(|v| v.as_bool())
            .unwrap_or(true);
        object.insert(
            "rewrite_policy".into(),
            serde_json::Value::String(if enabled { "adaptive" } else { "off" }.into()),
        );
    } else {
        object.remove("rewrite_enabled");
    }

    if !object.contains_key("speech") {
        let legacy_whisper = object.remove("whisper");
        let prewarm = legacy_whisper
            .as_ref()
            .and_then(|v| v.get("prewarm_on_launch"))
            .and_then(|v| v.as_bool())
            .unwrap_or(true);
        object.insert(
            "speech".into(),
            serde_json::json!({
                "engine": "automatic",
                "preferred_locale": "system",
                "fallback_model_id": DEFAULT_WHISPER_MODEL,
                "prewarm_on_launch": prewarm,
                "preparation_version": 0
            }),
        );
    } else {
        object.remove("whisper");
    }
}

fn migrate_settings(mut settings: Settings) -> Settings {
    // Earlier releases displayed this preference but did not register an OS
    // login item, so migrate existing installs to the now-functional default.
    if settings.schema_version < 6 {
        settings.launch_at_login = true;
    }
    if settings.schema_version < 8 {
        settings.privacy.save_history = false;
    }
    if settings.speech.preferred_locale == "system" {
        settings.speech.preferred_locale = "en-US".into();
    }
    settings.schema_version = 8;
    settings.rewrite_policy = RewritePolicy::Off;
    settings.privacy.never_save_audio = true;
    settings.analytics_opt_in = false;
    settings.crash_reporting_opt_in = false;
    if settings.rewrite_prompt.trim() == LEGACY_REWRITE_PROMPT {
        settings.rewrite_prompt = DEFAULT_REWRITE_PROMPT.to_string();
    }
    settings
}

pub fn validate_settings(settings: &Settings) -> Result<(), ConfigError> {
    if settings.session_cap_seconds == 0 || settings.session_cap_seconds > 120 {
        return Err(ConfigError::Io(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "recording limit must be 1–120 seconds",
        )));
    }
    if settings.speech.example_sentence.chars().count() > 300 {
        return Err(ConfigError::Io(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "example sentence must be at most 300 characters",
        )));
    }
    if !["base.en", "small.en", "large-v3-turbo-q5_0"]
        .contains(&settings.speech.fallback_model_id.as_str())
    {
        return Err(ConfigError::Io(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "unregistered speech model",
        )));
    }
    if ![
        "openai_whisper-base.en",
        "openai_whisper-small.en",
        "openai_whisper-large-v3-v20240930_turbo",
    ]
    .contains(&settings.speech.whisperkit_model_id.as_str())
    {
        return Err(ConfigError::Io(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "unregistered WhisperKit model",
        )));
    }
    if !["Option+Ctrl", "Fn"].contains(&settings.hotkey.label.as_str()) {
        return Err(ConfigError::Io(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "unsupported hotkey binding",
        )));
    }
    Ok(())
}

pub fn save_settings(settings: &Settings) -> Result<(), ConfigError> {
    let Some(path) = settings_path() else {
        return Ok(());
    };
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(parent, fs::Permissions::from_mode(0o700))?;
        }
    }
    validate_settings(settings)?;
    let mut safe = settings.clone();
    safe.rewrite_policy = RewritePolicy::Off;
    safe.privacy.never_save_audio = true;
    safe.analytics_opt_in = false;
    safe.crash_reporting_opt_in = false;
    let data = serde_json::to_string_pretty(&safe)?;
    write_atomic(&path, data.as_bytes())?;
    Ok(())
}

fn write_atomic(path: &std::path::Path, data: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    static REVISION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let id = REVISION.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let temp = path.with_extension(format!("{}.{}.tmp", std::process::id(), id));
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let result = (|| {
        let mut file = options.open(&temp)?;
        file.write_all(data)?;
        file.sync_all()?;
        if path.exists()
            && fs::read(path)
                .ok()
                .is_some_and(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).is_ok())
        {
            let backup = path.with_extension("json.bak");
            fs::copy(path, &backup)?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(backup, fs::Permissions::from_mode(0o600))?;
            }
        }
        fs::rename(&temp, path)?;
        if let Some(parent) = path.parent() {
            fs::File::open(parent)?.sync_all()?;
        }
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(temp);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_settings_hybrid_mode() {
        let s = Settings::default();
        assert_eq!(s.quality_mode, QualityMode::Hybrid);
        assert_eq!(s.rewrite_policy, RewritePolicy::Off);
        assert!(!s.privacy.save_history);
        assert_eq!(s.speech.engine, TranscriptionEnginePreference::Automatic);
        assert_eq!(s.speech.fallback_model_id, DEFAULT_WHISPER_MODEL);
        assert!(s.launch_at_login);
        assert_eq!(s.max_history_entries(), u32::MAX);
        assert!(s.rewrite_prompt.contains("Repair technical terms"));
    }

    #[test]
    fn custom_endpoint_has_no_default_base_url() {
        assert_eq!(ProviderKind::CustomEndpoint.default_base_url(), None);
        let mut cfg = ProviderConfig::default_transcription();
        cfg.kind = ProviderKind::CustomEndpoint;
        cfg.base_url = Some("http://raspberrypi.local:8080/v1".into());
        assert_eq!(cfg.resolved_base_url(), "http://raspberrypi.local:8080/v1");
    }

    #[test]
    fn migration_enables_the_new_functional_login_item() {
        let old = Settings {
            schema_version: 5,
            launch_at_login: false,
            ..Settings::default()
        };

        let migrated = migrate_settings(old);

        assert_eq!(migrated.schema_version, 8);
        assert!(migrated.launch_at_login);
    }

    #[test]
    fn migration_preserves_an_explicit_current_opt_out() {
        let current = Settings {
            launch_at_login: false,
            ..Settings::default()
        };

        let migrated = migrate_settings(current);

        assert!(!migrated.launch_at_login);
    }

    #[test]
    fn v6_json_migrates_rewrite_and_whisper_settings() {
        let mut value = serde_json::to_value(Settings::default()).unwrap();
        let object = value.as_object_mut().unwrap();
        object.remove("speech");
        object.remove("rewrite_policy");
        object.insert("schema_version".into(), 6.into());
        object.insert("rewrite_enabled".into(), false.into());
        object.insert(
            "whisper".into(),
            serde_json::json!({"model_id": "small.en", "prewarm_on_launch": false}),
        );

        migrate_settings_json(&mut value);
        let migrated: Settings = serde_json::from_value(value).unwrap();
        assert_eq!(migrated.rewrite_policy, RewritePolicy::Off);
        assert!(!migrated.speech.prewarm_on_launch);
        assert_eq!(migrated.speech.fallback_model_id, DEFAULT_WHISPER_MODEL);
    }
}
