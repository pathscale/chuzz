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
export function Toolbar(): JSX.Element {
  const browser = useBrowser();
  const [typed, setTyped] = createSignal("");
  const isLoading = () => browser.activeTab()?.status === "loading";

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
      <Button
        id={isLoading() ? "chuzz-stop" : "chuzz-reload"}
        variant="outline"
        size="sm"
        width="square"
        title={isLoading() ? "Stop loading" : "Reload tab"}
        aria-label={isLoading() ? "Stop loading" : "Reload tab"}
        onClick={() => (isLoading() ? browser.stop() : browser.reload())}
      >
        {isLoading() ? <StopIcon /> : <ReloadIcon />}
      </Button>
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
    </NavigationBar>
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
