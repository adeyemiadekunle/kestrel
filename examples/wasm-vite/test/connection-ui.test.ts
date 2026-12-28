import assert from "node:assert/strict";
import { test } from "node:test";
import {
  connectedProxyProviders,
  hasConnectedApi,
  pickDefaultModel,
  starterSuggestions,
  terminalBarState,
  visibleModelSpecs,
  type CatalogModel,
} from "../src/connection-ui.ts";

const CATALOG: CatalogModel[] = [
  { spec: "nvidia/nemotron-3.5-super-vl-120b-a12b", provider: "nvidia" },
  { spec: "gemini/gemini-3.5-flash-lite", provider: "gemini" },
  { spec: "openai/gpt-6.2-sol", provider: "openai" },
  { spec: "anthropic/claude-sonnet-5-6", provider: "anthropic" },
  { spec: "ollama/qwen3-coder:latest", provider: "ollama" },
];

const OPTIONS = {
  firstProxyChoice: "nvidia/nemotron-3.5-super-vl-120b-a12b",
  openRouterDefault: "openrouter/nvidia/nemotron-3.5-super-vl:free",
};

test("no API key (even with unauthenticated ollama) stays in demo mode", () => {
  const state = { openRouterKey: false, proxyProviders: ["ollama"] };
  assert.deepEqual(connectedProxyProviders(state.proxyProviders), []);
  assert.equal(hasConnectedApi(state), false);
  assert.equal(pickDefaultModel(state, CATALOG, OPTIONS), "demo");
  assert.deepEqual(starterSuggestions(state), ["Fix the failing test", "Find every TODO", "/key"]);
  assert.deepEqual(visibleModelSpecs(state, CATALOG), ["demo", "ollama/qwen3-coder:latest"]);
  assert.deepEqual(terminalBarState(state), {
    connected: false,
    showModelPicker: false,
    showDemoBanner: true,
    title: "Try it here",
    keyButtonLabel: "Use your key",
  });
});

test("OpenRouter key connected hides demo from models, chips, and bar", () => {
  const state = { openRouterKey: true, proxyProviders: [] };
  assert.equal(hasConnectedApi(state), true);
  assert.equal(pickDefaultModel(state, CATALOG, OPTIONS), OPTIONS.openRouterDefault);
  assert.deepEqual(starterSuggestions(state), []);
  const models = visibleModelSpecs(state, CATALOG, {
    openRouterDefault: OPTIONS.openRouterDefault,
    openRouterModels: ["openrouter/google/gemini-2.5-flash:free", OPTIONS.openRouterDefault],
  });
  assert.equal(models.includes("demo"), false);
  assert.deepEqual(models, [OPTIONS.openRouterDefault, "openrouter/google/gemini-2.5-flash:free"]);
  assert.deepEqual(terminalBarState(state), {
    connected: true,
    showModelPicker: true,
    showDemoBanner: false,
    title: "Kestrel",
    keyButtonLabel: "OpenRouter · Manage key",
  });
});

test("local proxy API key (e.g. Gemini) auto-selects provider and hides all demo affordances", () => {
  const state = { openRouterKey: false, proxyProviders: ["gemini", "ollama"] };
  assert.equal(hasConnectedApi(state), true);
  assert.equal(pickDefaultModel(state, CATALOG, OPTIONS), "gemini/gemini-3.5-flash-lite");
  assert.deepEqual(starterSuggestions(state), []);
  const models = visibleModelSpecs(state, CATALOG);
  assert.equal(models.includes("demo"), false);
  assert.deepEqual(models, ["gemini/gemini-3.5-flash-lite", "ollama/qwen3-coder:latest"]);
  assert.deepEqual(terminalBarState(state), {
    connected: true,
    showModelPicker: true,
    showDemoBanner: false,
    title: "Kestrel",
    keyButtonLabel: "Gemini · Manage key",
  });
});

test("NVIDIA proxy key still prefers firstProxyChoice and multiple APIs show count", () => {
  const state = { openRouterKey: false, proxyProviders: ["gemini", "nvidia", "ollama"] };
  assert.equal(pickDefaultModel(state, CATALOG, OPTIONS), OPTIONS.firstProxyChoice);
  assert.equal(terminalBarState(state).keyButtonLabel, "2 APIs · Manage key");
});
