import { AddressBar, NavigationBar } from "@chuzz/ui";
import { Button } from "@pathscale/ui";
import type { JSX } from "@solidjs/web";
import { createEffect, createSignal } from "solid-js";
import { useBrowser } from "~/stores/browser";
import { t } from "~/stores/i18n";

/**
 * The address bar and reload/stop control.
 *
 * Ported from `toolbar.rs`, including the one subtlety there: the field tracks
 * the active tab's URL, but only when that URL actually changes. An effect that
 * re-ran on every render would overwrite each keystroke with the current
 * address, and the field could never hold anything typed.
 */
export function Toolbar(props: { onOpenSettings: () => void }): JSX.Element {
  const browser = useBrowser();
  const [typed, setTyped] = createSignal("");
  const isLoading = () => browser.activeTab()?.status === "loading";
  const canGoBack = () => browser.activeTab()?.canGoBack ?? false;
  const canGoForward = () => browser.activeTab()?.canGoForward ?? false;

  // Solid 2 splits this in two: the compute function tracks, and the effect
  // function receives its value and the previous one. The single-argument
  // Solid 1 form throws at runtime, because the missing effect argument is
  // called as a function. See the note in `stores/browser.tsx`.
  createEffect(
    () => browser.activeTab()?.url ?? "",
    (url, previous) => {
      if (url !== previous) {
        setTyped(url === "about:blank" ? "" : url);
      }
    },
  );

  return (
    <NavigationBar>
      <div class="nav-controls">
        <Button
          id="chuzz-back"
          class="chrome-icon-btn"
          variant="ghost"
          size="sm"
          width="square"
          disabled={!canGoBack()}
          title="Back"
          aria-label="Back"
          onClick={() => browser.goBack()}
        >
          <BackIcon />
        </Button>
        <Button
          id="chuzz-forward"
          class="chrome-icon-btn"
          variant="ghost"
          size="sm"
          width="square"
          disabled={!canGoForward()}
          title="Forward"
          aria-label="Forward"
          onClick={() => browser.goForward()}
        >
          <ForwardIcon />
        </Button>
        <Button
          id={isLoading() ? "chuzz-stop" : "chuzz-reload"}
          class="chrome-icon-btn"
          variant="ghost"
          size="sm"
          width="square"
          title={isLoading() ? "Stop loading" : "Reload tab"}
          aria-label={isLoading() ? "Stop loading" : "Reload tab"}
          onClick={() => (isLoading() ? browser.stop() : browser.reload())}
        >
          {isLoading() ? <StopIcon /> : <ReloadIcon />}
        </Button>
      </div>
      <AddressBar
        id="chuzz-address-bar"
        value={typed()}
        invalid={browser.state.addressInvalid}
        placeholder={t("browser.addressPlaceholder")}
        onInput={(event: Event) => {
          browser.clearAddressError();
          setTyped((event.target as HTMLInputElement).value);
        }}
      />
      <MemoryBadge />
      <Button
        id="chuzz-settings"
        class="chrome-icon-btn"
        variant="ghost"
        size="sm"
        width="square"
        title={t("browser.settings")}
        aria-label={t("browser.settings")}
        onClick={props.onOpenSettings}
      >
        <CogIcon />
      </Button>
    </NavigationBar>
  );
}

function BackIcon(): JSX.Element {
  return (
    <svg
      viewBox="0 0 24 24"
      width="16"
      height="16"
      fill="none"
      stroke="currentColor"
      stroke-width="2"
      stroke-linecap="round"
      stroke-linejoin="round"
      aria-hidden="true"
      xmlns="http://www.w3.org/2000/svg"
    >
      <path d="M19 12H5" />
      <path d="M12 19l-7-7 7-7" />
    </svg>
  );
}

function ForwardIcon(): JSX.Element {
  return (
    <svg
      viewBox="0 0 24 24"
      width="16"
      height="16"
      fill="none"
      stroke="currentColor"
      stroke-width="2"
      stroke-linecap="round"
      stroke-linejoin="round"
      aria-hidden="true"
      xmlns="http://www.w3.org/2000/svg"
    >
      <path d="M5 12h14" />
      <path d="M12 5l7 7-7 7" />
    </svg>
  );
}

function CogIcon(): JSX.Element {
  return (
    <svg
      viewBox="0 0 24 24"
      width="16"
      height="16"
      fill="currentColor"
      aria-hidden="true"
      xmlns="http://www.w3.org/2000/svg"
    >
      <path d="M12 15.5A3.5 3.5 0 0 1 8.5 12A3.5 3.5 0 0 1 12 8.5a3.5 3.5 0 0 1 3.5 3.5a3.5 3.5 0 0 1-3.5 3.5m7.43-2.53c.04-.32.07-.64.07-.97s-.03-.66-.07-1l2.11-1.63c.19-.15.24-.42.12-.64l-2-3.46c-.12-.22-.39-.31-.61-.22l-2.49 1c-.52-.39-1.06-.73-1.69-.98l-.37-2.65A.506.506 0 0 0 14 2h-4c-.25 0-.46.18-.5.42l-.37 2.65c-.63.25-1.17.59-1.69.98l-2.49-1c-.22-.09-.49 0-.61.22l-2 3.46c-.13.22-.07.49.12.64L4.57 11c-.04.34-.07.67-.07 1s.03.65.07.97l-2.11 1.66c-.19.15-.25.42-.12.64l2 3.46c.12.22.39.3.61.22l2.49-1.01c.52.4 1.06.74 1.69.99l.37 2.65c.04.24.25.42.5.42h4c.25 0 .46-.18.5-.42l.37-2.65c.63-.26 1.17-.59 1.69-.99l2.49 1.01c.22.08.49 0 .61-.22l2-3.46c.12-.22.07-.49-.12-.64z" />
    </svg>
  );
}

function ReloadIcon(): JSX.Element {
  return (
    <svg
      viewBox="0 0 24 24"
      width="15"
      height="15"
      fill="none"
      stroke="currentColor"
      stroke-width="2"
      stroke-linecap="round"
      stroke-linejoin="round"
      aria-hidden="true"
      xmlns="http://www.w3.org/2000/svg"
    >
      <path d="M21 12a9 9 0 1 1-2.64-6.36" />
      <path d="M21 3v6h-6" />
    </svg>
  );
}

function StopIcon(): JSX.Element {
  return (
    <svg
      viewBox="0 0 24 24"
      width="15"
      height="15"
      fill="none"
      stroke="currentColor"
      stroke-width="2.2"
      stroke-linecap="round"
      stroke-linejoin="round"
      aria-hidden="true"
      xmlns="http://www.w3.org/2000/svg"
    >
      <path d="M18 6L6 18" />
      <path d="M6 6l12 12" />
    </svg>
  );
}

function formatMem(bytes?: number): string {
  const b = bytes ?? 0;
  if (b >= 1024 * 1024) {
    const mb = b / (1024 * 1024);
    return mb >= 100 ? `${mb.toFixed(0)}M` : `${mb.toFixed(1)}M`;
  }
  if (b >= 1024) {
    return `${Math.round(b / 1024)}K`;
  }
  return `${b}B`;
}

function MemoryBadge(): JSX.Element {
  const browser = useBrowser();
  return (
    <div
      id="chuzz-memory-badge"
      title="Memory breakdown: JS Data | Execution Code | Presentation Layer"
      style={{
        display: "flex",
        "align-items": "center",
        gap: "6px",
        padding: "2px 8px",
        "font-size": "11px",
        "font-variant-numeric": "tabular-nums",
        "white-space": "nowrap",
        opacity: "0.78",
        "user-select": "none",
      }}
    >
      <span>Data {formatMem(browser.state.status.memoryDataBytes)}</span>
      <span style={{ opacity: "0.45" }}>|</span>
      <span>Exec {formatMem(browser.state.status.memoryExecBytes)}</span>
      <span style={{ opacity: "0.45" }}>|</span>
      <span>Pres {formatMem(browser.state.status.memoryPresBytes)}</span>
    </div>
  );
}
