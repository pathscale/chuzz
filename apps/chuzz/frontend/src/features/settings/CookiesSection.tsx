import { Button, Flex, Text } from "@pathscale/ui";
import { For, Show, type JSX } from "@solidjs/web";
import { createSignal } from "solid-js";
import { api } from "~/api";
import type { DomainCookieUsage } from "~/types";

function formatBytes(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  return `${(bytes / 1024).toFixed(1)} KB`;
}

export function CookiesSection(): JSX.Element {
  const [domains, setDomains] = createSignal<DomainCookieUsage[]>([]);
  const [busy, setBusy] = createSignal(false);

  async function refresh(): Promise<void> {
    setBusy(true);
    try {
      const usage = await api.cookieUsage();
      setDomains(usage.slice(0, 10));
    } finally {
      setBusy(false);
    }
  }

  async function prune(domain: string): Promise<void> {
    setBusy(true);
    try {
      await api.pruneCookieDomain(domain);
      await refresh();
    } finally {
      setBusy(false);
    }
  }

  void refresh();

  return (
    <Flex as="div" direction="col" gap="sm">
      <Flex as="div" align="center" justify="between" gap="md">
        <Text size="sm" variant="muted">
          Cookies
        </Text>
        <Button
          id="chuzz-cookies-refresh"
          variant="outline"
          size="sm"
          state={busy() ? "disabled" : undefined}
          onClick={() => void refresh()}
        >
          Refresh
        </Button>
      </Flex>
      <Show
        when={domains().length > 0}
        fallback={<Text size="xs" variant="muted">No stored cookies.</Text>}
      >
        <For each={domains()}>
          {(entry) => (
            <Flex as="div" align="center" gap="md">
              <Flex as="div" direction="col" grow>
                <Text size="sm">{entry.domain || "(host-only)"}</Text>
                <Text size="xs" variant="muted">
                  {entry.count} cookies, {formatBytes(entry.bytes)}
                </Text>
              </Flex>
              <Button
                variant="outline"
                size="sm"
                state={busy() ? "disabled" : undefined}
                onClick={() => void prune(entry.domain)}
              >
                Prune
              </Button>
            </Flex>
          )}
        </For>
      </Show>
    </Flex>
  );
}
