export const REPO_URL = "https://github.com/goatty-dev/goatty";
export const RELEASES_URL = `${REPO_URL}/releases`;
export const LATEST_RELEASE_URL = `${RELEASES_URL}/latest`;

export type Platform = "windows" | "linux" | "mac" | "other";

/** Best-effort guess at the visitor's desktop OS, for picking defaults only. */
export function detectPlatform(): Platform {
  const ua = navigator.userAgent.toLowerCase();
  if (/android|iphone|ipad|ipod/.test(ua)) return "other";
  if (ua.includes("windows")) return "windows";
  if (ua.includes("mac os x") || ua.includes("macintosh")) return "mac";
  if (/linux|x11|cros/.test(ua)) return "linux";
  return "other";
}

/**
 * On macOS, show goatty's own shortcuts with Cmd, like goatty does there:
 * every `[data-mac-keys="Cmd+Shift+P"]` element's <kbd>s get those keys.
 */
export function showMacKeys(root: ParentNode = document): void {
  if (detectPlatform() !== "mac") return;
  for (const el of root.querySelectorAll<HTMLElement>("[data-mac-keys]")) {
    const kbds = el.querySelectorAll("kbd");
    const keys = (el.dataset.macKeys ?? "").split("+");
    if (kbds.length !== keys.length) continue;
    kbds.forEach((kbd, i) => {
      kbd.textContent = keys[i];
    });
  }
}
