import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import General from "../pages/General";
import type { Settings } from "@/shared/types";
import { commands, events } from "@/shared/tauri";
vi.mock("@/shared/tauri", () => ({
  commands: {
    getPermissionStatus: vi.fn(), getSpeechCapabilities: vi.fn(), requestMicrophone: vi.fn(),
    openAccessibilitySettings: vi.fn(), prepareSpeechModels: vi.fn(), practiceStart: vi.fn(),
    practiceStop: vi.fn(), cancelPractice: vi.fn(), completeOnboarding: vi.fn(),
  },
  events: { onPracticeExpired: vi.fn(), onSpeechPreparationProgress: vi.fn().mockResolvedValue(() => {}) },
}));
const settings = { onboarding_complete: false, launch_at_login: false,
  speech: { preparation_version: 0, example_sentence: "" } } as Settings;
afterEach(cleanup);
beforeEach(() => {
  vi.mocked(commands.cancelPractice).mockResolvedValue();
  vi.mocked(events.onPracticeExpired).mockResolvedValue(() => {});
  vi.mocked(events.onSpeechPreparationProgress).mockResolvedValue(() => {});
  vi.mocked(commands.getPermissionStatus).mockResolvedValue({ accessibility_granted: true, microphone_authorization: 1,
    accessibility_hint: "", microphone_hint: "", input_monitoring_hint: "", input_monitoring_granted: false });
  vi.mocked(commands.getSpeechCapabilities).mockResolvedValue({ fallback_model_ready: true, fallback_model_loaded: true, ready: true, preparation_required: false } as Awaited<ReturnType<typeof commands.getSpeechCapabilities>>);
  vi.mocked(commands.practiceStart).mockResolvedValue();
  vi.mocked(commands.practiceStop).mockResolvedValue("Please check build 42 before we deploy.");
  vi.mocked(commands.completeOnboarding).mockResolvedValue();
});
describe("offline onboarding", () => {
  it("requires successful practice before setup can complete", async () => {
    const update = vi.fn(); render(<General settings={settings} update={update} />);
    const finish = screen.getByRole("button", { name: "Finish setup" }) as HTMLButtonElement;
    expect(finish.disabled).toBe(true);
    await waitFor(() => expect((screen.getByRole("button", { name: "Start practice" }) as HTMLButtonElement).disabled).toBe(false));
    fireEvent.click(screen.getByRole("button", { name: "Start practice" }));
    await screen.findByRole("button", { name: "Stop practice" });
    fireEvent.click(screen.getByRole("button", { name: "Stop practice" }));
    await screen.findByText("Please check build 42 before we deploy.");
    await waitFor(() => expect(finish.disabled).toBe(false));
    fireEvent.click(finish);
    await waitFor(() => expect(update).toHaveBeenCalledWith({ onboarding_complete: true }));
  });
  it("does not allow recording without microphone permission", async () => {
    vi.mocked(commands.getPermissionStatus).mockResolvedValue({ accessibility_granted: true, microphone_authorization: 2 } as Awaited<ReturnType<typeof commands.getPermissionStatus>>);
    render(<General settings={settings} update={vi.fn()} />);
    await screen.findByText(/Permission needed/);
    expect((screen.getByRole("button", { name: "Start practice" }) as HTMLButtonElement).disabled).toBe(true);
  });
  it("shows installation failures and permits retry", async () => {
    vi.mocked(commands.getSpeechCapabilities).mockResolvedValue({ fallback_model_ready: false, preparation_required: true } as Awaited<ReturnType<typeof commands.getSpeechCapabilities>>);
    vi.mocked(commands.prepareSpeechModels).mockRejectedValue(new Error("Not enough disk space"));
    render(<General settings={settings} update={vi.fn()} />);
    fireEvent.click(await screen.findByRole("button", { name: "Install speech model" }));
    expect((await screen.findByRole("alert")).textContent).toContain("Not enough disk space");
    expect((screen.getByRole("button", { name: "Install speech model" }) as HTMLButtonElement).disabled).toBe(false);
  });
  it("keeps completion disabled when no speech was recognized", async () => {
    vi.mocked(commands.practiceStop).mockResolvedValue("");
    render(<General settings={settings} update={vi.fn()} />);
    await waitFor(() => expect((screen.getByRole("button", { name: "Start practice" }) as HTMLButtonElement).disabled).toBe(false));
    fireEvent.click(screen.getByRole("button", { name: "Start practice" }));
    fireEvent.click(await screen.findByRole("button", { name: "Stop practice" }));
    await screen.findByRole("alert");
    expect((screen.getByRole("button", { name: "Finish setup" }) as HTMLButtonElement).disabled).toBe(true);
  });
});
