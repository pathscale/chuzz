import { Tab as BrowserTab, TabList, TitleBar } from "@chuzz/ui";
import { Button } from "@pathscale/ui";
import type { JSX } from "@solidjs/web";
import { For, Show } from "solid-js";
import { useBrowser } from "~/stores/browser";
import { t } from "~/stores/i18n";
import type { Tab } from "~/types";

/**
 * The titlebar: tabs sit in the window's title row, beside the traffic lights.
 *
 * Ported from `tab_strip.rs`. Two behaviours from there are load-bearing and
 * easy to lose: the close affordance is always mounted and only faded, so the
 * pill never resizes under the pointer, and clicking it stops propagation so
 * the click does not also select the tab it is about to remove.
 */
export function BrowserHeader(): JSX.Element {
  const browser = useBrowser();

  return (
    <TitleBar>
      {/* Spacing lives in the Layout with the rest of the strip's geometry,
          rather than half here and half there. */}
      <TabList>
        {/* Tabs.List currently requires ResizeObserver, which Blitz does not
            expose. The UI tab primitives retain selection, ARIA state, and
            keyboard navigation without its animated measurement layer. */}
        {/* Wrapped for the same reason as `PageArea`: a Layout resolves its
            children once, so a `For` sitting directly here would be frozen at
            the empty tab list it saw on the first render. */}
        <div class="tab-strip__items">
          <For each={browser.state.tabs}>
            {(tab) => <TabPill tab={tab} isActive={tab.id === browser.state.activeTabId} />}
          </For>
        </div>
        <Button
          id="chuzz-new-tab"
          class="chrome-icon-btn"
          variant="ghost"
          size="sm"
          width="square"
          title={t("browser.newTab")}
          aria-label={t("browser.newTab")}
          onClick={() => browser.openTab()}
        >
          <PlusIcon />
        </Button>
        <Show when={browser.activeTab()?.engine}>
          <Button id="chuzz-compare" variant="ghost" size="sm"
            title="Open this URL in a new tab with the other JavaScript engine"
            onClick={() => browser.compareTab()}>
            {browser.activeTab()?.engine === "V8" ? "Compare default" : "Compare V8"}
          </Button>
        </Show>
      </TabList>

      <Show when={browser.state.status.sleepingWarning}>
        <span role="status">Sleeping tab memory is above 80%</span>
      </Show>
    </TitleBar>
  );
}

function PlusIcon(): JSX.Element {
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
      <path d="M12 5v14" />
      <path d="M5 12h14" />
    </svg>
  );
}

function TabPill(props: { tab: Tab; isActive: boolean }): JSX.Element {
  const tabTitle = () => {
    const { engine, scriptError, scriptMs, title, lifecycle } = props.tab;
    const baseTitle = !title || title === "about:blank" ? "New Tab" : title;
    const state = lifecycle === "sleeping" ? " (Sleeping)" : lifecycle === "waking" ? " (Waking)" : "";
    if (!engine) return baseTitle + state;
    const timing = scriptMs == null ? "" : " " + scriptMs.toFixed(1) + "ms";
    const error = scriptError ? " / " + scriptError : "";
    return "[" + engine + timing + "] " + baseTitle + state + error;
  };
  const browser = useBrowser();
  const selectAndFocus = (offset: number | "first" | "last") => {
    const tabs = browser.state.tabs;
    const current = tabs.findIndex((tab) => tab.id === props.tab.id);
    const index =
      offset === "first"
        ? 0
        : offset === "last"
          ? tabs.length - 1
          : (current + offset + tabs.length) % tabs.length;
    const next = tabs[index];
    if (!next) return;
    browser.selectTab(next.id);
    document.getElementById(`chuzz-tab-${next.id}`)?.focus();
  };

  return (
    <BrowserTab
      id={props.tab.id}
      title={tabTitle()}
      status={props.tab.status}
      active={props.isActive}
      closable={browser.state.tabs.length > 1}
      closeLabel={`${t("browser.closeTab")}: ${props.tab.title}`}
      onSelect={() => browser.selectTab(props.tab.id)}
      onPrevious={() => selectAndFocus(-1)}
      onNext={() => selectAndFocus(1)}
      onFirst={() => selectAndFocus("first")}
      onLast={() => selectAndFocus("last")}
      onClose={() => browser.closeTab(props.tab.id)}
    />
  );
}
