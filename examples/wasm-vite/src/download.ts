import stats from "../stats.json" with { type: "json" };

/** The newest Kestrel Desktop. Its files have the version in their names. scripts/fetch-stats.ts asks GitHub for it. */
export const DESKTOP = stats.desktopVersion;

const FILES = `https://github.com/kunemi-group/kestrel-desktop/releases/download/v${DESKTOP}/Kestrel_${DESKTOP}`;

export interface Download {
  text: string;
  href: string;
}

/** What a browser says about the computer. Only some browsers name the chip. */
export interface Computer {
  userAgent: string;
  touchPoints: number;
  chip?: string;
}

/** The files that fit this computer: one, two if the browser of a Mac hides its chip, or none if there is no app for it. */
export function filesFor({ userAgent, touchPoints, chip }: Computer): Download[] {
  if (/android|iphone|ipad|ipod|mobile|cros/i.test(userAgent)) return [];
  if (/windows nt/i.test(userAgent)) return [{ text: "Download for Windows", href: `${FILES}_x64-setup.exe` }];
  if (/macintosh/i.test(userAgent)) {
    // An iPad says that it is a Mac, but no Mac has a touch screen.
    if (touchPoints > 1) return [];
    const apple = `${FILES}_aarch64.dmg`;
    const intel = `${FILES}_x64.dmg`;
    if (chip === "arm") return [{ text: "Download for Mac", href: apple }];
    if (chip === "x86") return [{ text: "Download for Mac", href: intel }];
    return [
      { text: "Mac with an Apple chip", href: apple },
      { text: "Mac with an Intel chip", href: intel },
    ];
  }
  if (/linux/i.test(userAgent) && chip !== "arm" && !/aarch64|arm/i.test(userAgent)) {
    return [{ text: "Download for Linux", href: `${FILES}_amd64.AppImage` }];
  }
  return [];
}

/** Asks the browser for the chip. Safari and Firefox do not tell. */
async function chip(): Promise<string | undefined> {
  const { userAgentData } = navigator as Navigator & {
    userAgentData?: { getHighEntropyValues(names: string[]): Promise<{ architecture?: string }> };
  };
  try {
    return (await userAgentData?.getHighEntropyValues(["architecture"]))?.architecture;
  } catch {
    return undefined;
  }
}

/** Whether the browser reports running on Windows. */
export function isWindows(userAgent: string): boolean {
  return /windows nt/i.test(userAgent);
}

/** Replaces the link to the release with the files for this computer. */
export async function showDownload(place: HTMLElement, others: HTMLElement) {
  const { userAgent, maxTouchPoints } = navigator;
  const files = filesFor({ userAgent, touchPoints: maxTouchPoints, chip: await chip() });
  if (files.length === 0) return;
  place.replaceChildren(
    ...files.map(({ text, href }, index) =>
      Object.assign(document.createElement("a"), {
        className: index === 0 ? "action primary" : "action secondary",
        textContent: text,
        href,
      }),
    ),
  );
  others.hidden = false;
}

/** On Windows, swaps the hero `curl | sh` block for the Windows Desktop installer + PowerShell CLI snippet (`6m`). */
export function adaptHeroForPlatform(commandBox: HTMLElement | null, aside: HTMLElement | null) {
  if (!commandBox || !aside || !isWindows(navigator.userAgent)) return;
  const switcher = commandBox.parentElement?.querySelector(".install-switcher");
  if (switcher) {
    const tabs = [...switcher.querySelectorAll<HTMLButtonElement>("[role='tab']")];
    const winTab = tabs.find((tab) => /winget|windows/i.test(`${tab.textContent ?? ""} ${tab.dataset.installCmd ?? ""}`));
    if (winTab) {
      for (const tab of tabs) tab.setAttribute("aria-selected", String(tab === winTab));
    }
  }
  const code = commandBox.querySelector("code");
  if (code) {
    code.textContent = "winget install Git.Git; cargo install kestrel-code --locked";
  }
  const downloadHref = `${FILES}_x64-setup.exe`;
  aside.innerHTML = `On Windows, download <a href="${downloadHref}">Kestrel Desktop (.exe)</a> or <a href="#install">install the CLI via PowerShell</a>.`;
}
