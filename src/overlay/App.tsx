import { useEffect, useRef, useState } from "react";
import { AnimatePresence, motion } from "framer-motion";
import { commands, events } from "@/shared/tauri";
import type { StateEvent, UiState, VocabularySuggestion } from "@/shared/types";
import { Waveform } from "./components/Waveform";
import { StateLabel } from "./components/StateLabel";

export default function App() {
  const [event, setEvent] = useState<StateEvent | null>(null);
  const [signal, setSignal] = useState(false);
  const [amplitude, setAmplitude] = useState(0);
  const [suggestion, setSuggestion] = useState<VocabularySuggestion | null>(null);
  const latestSession = useRef(0);
  const visible = suggestion !== null || (event !== null && event.ui_state !== "idle");
  const uiState: UiState = event?.ui_state ?? "idle";

  useEffect(() => {
    const unlistenState = events.onDictationState((nextEvent) => {
      if (nextEvent.session_id < latestSession.current) return;
      if (nextEvent.session_id > latestSession.current) {
        latestSession.current = nextEvent.session_id;
        setAmplitude(0); setSignal(false);
      }
      setEvent(nextEvent);
      if (nextEvent.ui_state === "listening") requestAnimationFrame(() => requestAnimationFrame(() => { void commands.overlayFrameShown(nextEvent.session_id); }));
    });
    const unlistenStatus = events.onInputStatus(([, hasSignal]) => setSignal(hasSignal));
    const unlistenAmp = events.onDictationAmplitude(setAmplitude);
    const unlistenSuggestion = events.onVocabularySuggestion(setSuggestion);
    const unlistenSuggestionCleared = events.onVocabularySuggestionCleared(() => setSuggestion(null));
    return () => {
      unlistenState.then((f) => f());
      unlistenStatus.then(f => f());
      unlistenAmp.then((f) => f());
      unlistenSuggestion.then((f) => f());
      unlistenSuggestionCleared.then((f) => f());
    };
  }, []);

  return (
    <div className="flex h-screen w-screen items-center justify-center bg-transparent">
      <AnimatePresence>
        {visible && (
          <motion.div
            initial={{ opacity: 0, scale: 0.9, y: 8 }}
            animate={{ opacity: 1, scale: 1, y: 0 }}
            exit={{ opacity: 0, scale: 0.9, y: 8 }}
            transition={{ duration: 0.16, ease: [0.22, 1, 0.36, 1] }}
            className="flex h-[52px] w-full items-center justify-center gap-2.5 rounded-pill bg-neutral-950/90 px-5 text-center text-white backdrop-blur-xl"
          >
            {suggestion ? (
              <>
                <span className="text-xs text-neutral-300">
                  Learn “{suggestion.term}” → “{suggestion.replacement}”?
                </span>
                <button
                  type="button"
                  className="rounded bg-accent px-2 py-1 text-xs font-medium text-white"
                  onClick={() => {
                    commands.respondToEditLearningSuggestion(true).finally(() => setSuggestion(null));
                  }}
                >
                  Learn
                </button>
                <button
                  type="button"
                  className="text-xs text-neutral-400"
                  onClick={() => {
                    commands.respondToEditLearningSuggestion(false).finally(() => setSuggestion(null));
                  }}
                >
                  Not now <span className="sr-only">(Escape)</span>
                </button>
              </>
            ) : uiState === "error" || uiState === "copied" ? (
              <StateLabel state={uiState} message={uiState === "error" ? event?.message ?? null : null} />
            ) : (
              // Recording and processing share one waveform so the hand-off
              // between them is a change of motion, not a swap of widgets.
              <Waveform
                amplitude={amplitude}
                mode={uiState === "listening" ? (signal ? "listening" : "idle") : "processing"}
              />
            )}
          </motion.div>
        )}
      </AnimatePresence>
    </div>
  );
}
