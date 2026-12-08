import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import type {
  AudioDeviceInfo,
  HistoryEntry,
  HistoryCorrectionResult,
  Settings,
  SpeechCapabilities,
  SpeechPreparationProgress,
  StateEvent,
  VocabularySuggestion,
} from "./types";

export const commands = {
  getSettings: () => invoke<Settings>("get_settings"),
  saveSettings: (settings: Settings) => invoke<void>("save_settings", { settings }),
  listHistory: (limit: number) => invoke<HistoryEntry[]>("list_history", { limit }),
  exportHistoryJson: (limit: number) => invoke<string>("export_history_json", { limit }),
  exportHistoryCsv: (limit: number) => invoke<string>("export_history_csv", { limit }),
  correctHistoryEntry: (id: string, correctedText: string) =>
    invoke<HistoryCorrectionResult>("correct_history_entry", { id, correctedText }),
  acceptVocabularySuggestion: (suggestion: VocabularySuggestion) =>
    invoke<void>("accept_vocabulary_suggestion", { suggestion }),
  dismissVocabularySuggestion: (suggestion: VocabularySuggestion) =>
    invoke<void>("dismiss_vocabulary_suggestion", { suggestion }),
  restoreVocabularySuggestion: (suggestion: VocabularySuggestion) =>
    invoke<void>("restore_vocabulary_suggestion", { suggestion }),
  respondToEditLearningSuggestion: (accepted: boolean) =>
    invoke<void>("respond_to_edit_learning_suggestion", { accepted }),
  listAudioDevices: () => invoke<AudioDeviceInfo[]>("list_audio_devices"),
  retryLast: () => invoke<void>("retry_last"),
  overlayFrameShown: (sessionId: number) => invoke<void>("overlay_frame_shown", { sessionId }),
  cancelCurrent: () => invoke<void>("cancel_current"),
  clearHistory: () => invoke<void>("clear_history"),
  latestResult: () => invoke<string | null>("latest_result"),
  dismissLatestResult: () => invoke<void>("dismiss_latest_result"),
  diagnostics: () => invoke<Record<string, unknown>>("diagnostics"),
  requestMicrophone: () => invoke<void>("request_microphone"),
  practiceStart: () => invoke<void>("practice_start"),
  cancelPractice: () => invoke<void>("cancel_practice"),
  practiceStop: () => invoke<string>("practice_stop"),
  installedModels: () => invoke<{ id: string; bytes: number; active: boolean }[]>("installed_models"),
  removeModel: (modelId: string) => invoke<void>("remove_model", { modelId }),
  openReleases: () => invoke<void>("open_releases"),
  getPermissionStatus: () =>
    invoke<{
      accessibility_hint: string;
      accessibility_granted: boolean;
      microphone_hint: string;
      microphone_authorization: number;
      input_monitoring_hint: string;
      input_monitoring_granted: boolean;
    }>("get_permission_status"),
  openAccessibilitySettings: () => invoke<void>("open_accessibility_settings"),
  openInputMonitoringSettings: () => invoke<void>("open_input_monitoring_settings"),
  pasteText: (text: string) => invoke<{ success: boolean }>("paste_text", { text }),
  whisperModelReady: () => invoke<boolean>("whisper_model_ready"),
  cancelModelInstall: () => invoke<void>("cancel_model_install"),
  getSpeechCapabilities: () => invoke<SpeechCapabilities>("get_speech_capabilities"),
  prepareSpeechModels: () => invoke<string>("prepare_speech_models"),
  completeOnboarding: () => invoke<void>("complete_onboarding"),
};

export const events = {
  onPracticeExpired: (cb: () => void): Promise<UnlistenFn> => listen("speech://practice-expired", cb),
  onInputStatus: (cb: (status: [boolean, boolean]) => void): Promise<UnlistenFn> => listen<[boolean, boolean]>("dictation://input-status", e => cb(e.payload)),
  onDictationState: (cb: (event: StateEvent) => void): Promise<UnlistenFn> =>
    listen<StateEvent>("dictation://state", (e) => cb(e.payload)),
  onDictationAmplitude: (cb: (level: number) => void): Promise<UnlistenFn> =>
    listen<number>("dictation://amplitude", (e) => cb(e.payload)),
  onVocabularySuggestion: (cb: (suggestion: VocabularySuggestion) => void): Promise<UnlistenFn> =>
    listen<VocabularySuggestion>("dictation://vocabulary-suggestion", (e) => cb(e.payload)),
  onVocabularySuggestionCleared: (cb: () => void): Promise<UnlistenFn> =>
    listen("dictation://vocabulary-suggestion-cleared", cb),
  onSpeechPreparationProgress: (cb: (progress: SpeechPreparationProgress) => void): Promise<UnlistenFn> =>
    listen<SpeechPreparationProgress>("speech://preparation-progress", (event) => cb(event.payload)),
};
