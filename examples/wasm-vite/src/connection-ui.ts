export interface CatalogModel {
  spec: string;
  provider: string;
}

export interface ConnectionState {
  openRouterKey: boolean;
  /** Providers reported by local Vite `/api/providers` (may include unauthenticated `"ollama"`). */
  proxyProviders: string[];
}

export interface TerminalBarState {
  connected: boolean;
  showModelPicker: boolean;
  showDemoBanner: boolean;
  title: string;
  keyButtonLabel: string;
}

/** Local proxy providers backed by an actual API key (excludes unauthenticated `"ollama"`). */
export function connectedProxyProviders(proxyProviders: string[]): string[] {
  return proxyProviders.filter((provider) => provider !== "ollama");
}

/** True whenever an OpenRouter key or a keyed local Vite `.env` provider is connected. */
export function hasConnectedApi(state: ConnectionState): boolean {
  return state.openRouterKey || connectedProxyProviders(state.proxyProviders).length > 0;
}

/** Picks the initial model on load or after disconnecting OpenRouter. Never picks `"demo"` if any API/key is connected. */
export function pickDefaultModel(
  state: ConnectionState,
  catalog: CatalogModel[],
  options: {
    firstProxyChoice: string;
    openRouterDefault: string;
  },
): string {
  if (state.openRouterKey) return options.openRouterDefault;

  const keyedProxy = connectedProxyProviders(state.proxyProviders);
  if (keyedProxy.length > 0) {
    const firstProvider = options.firstProxyChoice.split("/", 1)[0];
    if (keyedProxy.includes(firstProvider)) return options.firstProxyChoice;
    const match = catalog.find((m) => keyedProxy.includes(m.provider));
    if (match) return match.spec;
  }

  return "demo";
}

/**
 * Lists models available to the user.
 * When any API or key is connected, `"demo"` is excluded so demo affordances never appear.
 */
export function visibleModelSpecs(
  state: ConnectionState,
  catalog: CatalogModel[],
  extras: {
    openRouterModels?: string[];
    openRouterDefault?: string;
  } = {},
): string[] {
  const connected = hasConnectedApi(state);
  const seen = new Set<string>();
  const out: string[] = [];
  const push = (spec: string) => {
    if (!spec || seen.has(spec)) return;
    seen.add(spec);
    out.push(spec);
  };

  if (!connected) push("demo");

  if (state.openRouterKey) {
    if (extras.openRouterDefault) push(extras.openRouterDefault);
    for (const spec of extras.openRouterModels ?? []) push(spec);
  }

  const keyedProxy = connectedProxyProviders(state.proxyProviders);
  for (const m of catalog) {
    if (keyedProxy.includes(m.provider)) push(m.spec);
  }
  if (state.proxyProviders.includes("ollama")) {
    for (const m of catalog) {
      if (m.provider === "ollama") push(m.spec);
    }
  }

  return out;
}

/** Scripted demo prompt chips appear ONLY when no API/key is connected. */
export function starterSuggestions(state: ConnectionState): string[] {
  return hasConnectedApi(state) ? [] : ["Fix the failing test", "Find every TODO", "/key"];
}

/** Computes the terminal top-bar state for connected vs demo mode. */
export function terminalBarState(state: ConnectionState): TerminalBarState {
  if (!hasConnectedApi(state)) {
    return {
      connected: false,
      showModelPicker: false,
      showDemoBanner: true,
      title: "Try it here",
      keyButtonLabel: "Use your key",
    };
  }

  if (state.openRouterKey) {
    return {
      connected: true,
      showModelPicker: true,
      showDemoBanner: false,
      title: "Kestrel",
      keyButtonLabel: "OpenRouter · Manage key",
    };
  }

  const keyedProxy = connectedProxyProviders(state.proxyProviders);
  const label = keyedProxy.length === 1 ? capitalize(keyedProxy[0]) : `${keyedProxy.length} APIs`;
  return {
    connected: true,
    showModelPicker: true,
    showDemoBanner: false,
    title: "Kestrel",
    keyButtonLabel: `${label} · Manage key`,
  };
}

function capitalize(name: string): string {
  return name ? name[0].toUpperCase() + name.slice(1) : name;
}
