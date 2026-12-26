import type {
  DebugEntry,
  DiagnosticsState,
  DomainCookieUsage,
  PanelState,
  StatusReadout,
  Tab,
  TabId,
  UserAgentState,
} from "~/types";

/**
 * The shell surface, as the interface sees it.
 *
 * Commands are `invoke()` calls; {@link BrowserEvent} names are `listen()`
 * topics. The browser mutates its own state without being asked (a load
 * finishes, a page sets its title, a navigation is refused), so **every change
 * arrives as an event**. A command's return value updates the caller
 * optimistically and the event is what keeps the rest of the window honest.
 *
 * Two implementations satisfy this: `./izumo` talks to Rust, `./mock` is an
 * in-memory stand-in that lets the interface run under `rsbuild dev` with no
 * browser engine behind it. Nothing above this file knows which one it has.
 */
export interface BrowserApi {
  /** Every open tab, in strip order. */
  listTabs(): Promise<Tab[]>;
  /** Which tab is showing. */
  activeTabId(): Promise<TabId>;

  selectTab(id: TabId): Promise<void>;
  sleepTab(id: TabId): Promise<void>;
  wakeTab(id: TabId): Promise<void>;
  /**
   * Opens a tab on the home URL and returns it.
   *
   * The new tab is always selected: a browser that opened a tab you could not
   * see would be indistinguishable from one that did nothing.
   */
  openTab(url?: string, engine?: "default" | "v8"): Promise<Tab>;
  /**
   * Closes a tab. The last tab never closes, matching `tab_strip::close_tab`,
   * so this resolves without doing anything rather than rejecting.
   */
  closeTab(id: TabId): Promise<void>;

  /**
   * What a typed string means is Rust's decision, not the interface's: a URL, a
   * bare hostname, or nothing at all. A string that is neither is **not** a
   * search, and this resolves `false` so the address bar can show it was
   * refused rather than silently doing nothing.
   */
  navigate(id: TabId, input: string): Promise<boolean>;
  goBack(id: TabId): Promise<void>;
  goForward(id: TabId): Promise<void>;
  reload(id: TabId): Promise<void>;
  stop(id: TabId): Promise<void>;
  selectAddressAll(): Promise<void>;

  panelState(): Promise<PanelState>;
  setPanelCollapsed(collapsed: boolean): Promise<void>;
  toggleSection(section: keyof PanelState["sections"]): Promise<void>;

  status(): Promise<StatusReadout>;

  userAgent(): Promise<UserAgentState>;
  setUserAgentSpoofing(spoofing: boolean): Promise<UserAgentState>;

  cookieUsage(): Promise<DomainCookieUsage[]>;
  pruneCookieDomain(domain: string): Promise<number>;

  /** What the inspection and profiling switches are doing right now. */
  diagnostics(): Promise<DiagnosticsState>;
  /**
   * Apply both switches and report what actually took effect. Ignored, rather
   * than rejected, while the environment holds them.
   */
  setDiagnostics(inspection: boolean, profiling: boolean): Promise<DiagnosticsState>;

  /**
   * Everything the debugging panel has not seen. `since` is the highest `seq`
   * it holds; omitting it asks for the whole buffer.
   */
  debugLog(since?: number): Promise<DebugEntry[]>;

  on<K extends keyof BrowserEvents>(
    event: K,
    handler: (payload: BrowserEvents[K]) => void,
  ): Promise<Unlisten>;
}

export type Unlisten = () => void;

/**
 * Events the shell pushes up.
 *
 * `tabs-changed` carries the whole list rather than a delta. The list is small
 * and bounded by how many tabs a person opens; a delta protocol here would be
 * a reconciliation bug waiting to happen for no measurable gain.
 */
export interface BrowserEvents {
  "tabs-changed": Tab[];
  "active-tab-changed": TabId;
  "status-changed": StatusReadout;
  "panel-changed": PanelState;
  "debug-entry": DebugEntry;
  /**
   * The macOS View > View Source item was chosen.
   *
   * Carries no payload on purpose. What view source means depends on the active
   * tab, which the chrome already knows and already decides for Cmd-U; sending
   * a URL from the menu handler would be a second answer to the same question.
   */
  "menu-view-source": null;
}

export type BrowserEvent = keyof BrowserEvents;
