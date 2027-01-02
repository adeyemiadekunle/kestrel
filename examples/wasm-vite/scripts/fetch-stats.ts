import { existsSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const HERE = dirname(fileURLToPath(import.meta.url));
const OUT = resolve(HERE, "../stats.json");
const UA = "kestrel-site-stats (+https://github.com/kunemi-group/kestrel)";

export interface SiteStats {
  /** The newest version of Kestrel Desktop, which the download buttons give. */
  desktopVersion: string;
  updatedAt: string;
  githubStars: number;
  releaseDownloads: number;
  cratesDownloads: number;
  npmDownloads: number;
  pypiDownloads: number;
  totalDownloads: number;
}

const DEFAULT_STATS: SiteStats = {
  desktopVersion: "0.4.0",
  updatedAt: new Date().toISOString().slice(0, 10),
  githubStars: 0,
  releaseDownloads: 0,
  cratesDownloads: 0,
  npmDownloads: 0,
  pypiDownloads: 0,
  totalDownloads: 0,
};

async function fetchJson<T>(url: string, headers: Record<string, string> = {}): Promise<T | null> {
  try {
    const controller = new AbortController();
    const timer = setTimeout(() => controller.abort(), 8000);
    const res = await fetch(url, {
      headers: { "user-agent": UA, accept: "application/json", ...headers },
      signal: controller.signal,
    });
    clearTimeout(timer);
    if (!res.ok) return null;
    return (await res.json()) as T;
  } catch {
    return null;
  }
}

async function githubRepoStats(repo: string, headers: Record<string, string>): Promise<{ stars: number; downloads: number }> {
  const info = await fetchJson<{ stargazers_count?: number }>(`https://api.github.com/repos/${repo}`, headers);
  const releases = await fetchJson<{ assets?: { download_count?: number }[] }[]>(
    `https://api.github.com/repos/${repo}/releases?per_page=100`,
    headers,
  );
  const downloads = (releases ?? []).reduce(
    (sum, rel) => sum + (rel.assets ?? []).reduce((a, asset) => a + (asset.download_count ?? 0), 0),
    0,
  );
  return { stars: info?.stargazers_count ?? 0, downloads };
}

/** The version of the release that GitHub shows as the latest, or null if it does not say. */
async function latestVersion(repo: string, headers: Record<string, string>): Promise<string | null> {
  const release = await fetchJson<{ tag_name?: string }>(`https://api.github.com/repos/${repo}/releases/latest`, headers);
  return /^v(\d+\.\d+\.\d+)$/.exec(release?.tag_name ?? "")?.[1] ?? null;
}

async function cratesDownloads(crate: string): Promise<number> {
  const data = await fetchJson<{ crate?: { downloads?: number } }>(`https://crates.io/api/v1/crates/${crate}`);
  return data?.crate?.downloads ?? 0;
}

async function npmDownloads(pkg: string): Promise<number> {
  const encoded = encodeURIComponent(pkg);
  const data = await fetchJson<{ downloads?: number }>(
    `https://api.npmjs.org/downloads/point/2024-01-01:${new Date().toISOString().slice(0, 10)}/${encoded}`,
  );
  return data?.downloads ?? 0;
}

async function pypiDownloads(pkg: string): Promise<number> {
  const data = await fetchJson<{ data?: { last_month?: number } }>(`https://pypistats.org/api/packages/${pkg}/recent`);
  return data?.data?.last_month ?? 0;
}

async function main() {
  const existing: SiteStats = existsSync(OUT)
    ? { ...DEFAULT_STATS, ...JSON.parse(readFileSync(OUT, "utf8")) }
    : { ...DEFAULT_STATS };

  const ghToken = process.env.GH_TOKEN || process.env.GITHUB_TOKEN || "";
  const ghHeaders: Record<string, string> = ghToken ? { authorization: `Bearer ${ghToken}` } : {};

  const [desktopVersion, kestrelGh, desktopGh, cCore, cCode, cSdk, nSdk, nWasm, pySdk] = await Promise.all([
    latestVersion("kunemi-group/kestrel-desktop", ghHeaders),
    githubRepoStats("kunemi-group/kestrel", ghHeaders),
    githubRepoStats("kunemi-group/kestrel-desktop", ghHeaders),
    cratesDownloads("kestrel-code-core"),
    cratesDownloads("kestrel-code"),
    cratesDownloads("kestrel-sdk"),
    npmDownloads("@kestrel-code/sdk"),
    npmDownloads("@kestrel-code/wasm"),
    pypiDownloads("kestrel-code-sdk"),
  ]);

  const githubStars = Math.max(existing.githubStars, kestrelGh.stars + desktopGh.stars);
  const releaseDownloads = Math.max(existing.releaseDownloads, kestrelGh.downloads + desktopGh.downloads);
  const cratesTotal = Math.max(existing.cratesDownloads, cCore + cCode + cSdk);
  const npmTotal = Math.max(existing.npmDownloads, nSdk + nWasm);
  const pypiTotal = Math.max(existing.pypiDownloads, pySdk);
  const totalDownloads = releaseDownloads + cratesTotal + npmTotal + pypiTotal;

  const stats: SiteStats = {
    desktopVersion: desktopVersion ?? existing.desktopVersion,
    updatedAt: new Date().toISOString().slice(0, 10),
    githubStars,
    releaseDownloads,
    cratesDownloads: cratesTotal,
    npmDownloads: npmTotal,
    pypiDownloads: pypiTotal,
    totalDownloads,
  };

  writeFileSync(OUT, `${JSON.stringify(stats, null, 2)}\n`);
  console.log("Updated stats.json:", JSON.stringify(stats));
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  void main();
}
