import { createFileRoute } from "@tanstack/react-router";

import mark from "../../../port/assets/icon.png";
import screenshotLight from "../../../port/assets/screenshot-light.png";
import screenshot from "../../../port/assets/screenshot.png";
import { Icon } from "../icon";

export const Route = createFileRoute("/")({ component: Page });

const repo = "https://github.com/rokartur/rscode";
const latest = `${repo}/releases/latest`;
// Windows ships as a pre-release, which /releases/latest skips.
const platforms = [
  { os: "macos", name: "macOS", icon: "apple", href: latest },
  { os: "linux", name: "Linux", icon: "terminal-linux", href: latest },
  { os: "windows", name: "Windows", icon: "windows", href: `${repo}/releases` },
] as const;

function Page() {
  return (
    <main className="mx-auto flex max-w-6xl flex-col items-start gap-8 px-6 py-16 lg:px-10 lg:py-24">
      <img src={mark} alt="" width="256" height="256" className="size-20" />
      <h1 className="text-4xl font-bold text-strong lg:text-5xl">
        Visual Studio Code, rebuilt in Rust
      </h1>
      <p className="flex flex-wrap gap-3">
        {platforms.map((platform) => (
          <DownloadAction key={platform.os} platform={platform} />
        ))}
      </p>
      <picture className="mt-8">
        <source srcSet={screenshotLight} media="(prefers-color-scheme: light)" />
        <img
          src={screenshot}
          alt="RSCode with the VS Code source open"
          width="1600"
          height="1200"
          className="w-full rounded-lg border border-line"
        />
      </picture>
      <p className="text-sm">
        Not affiliated with Microsoft. Visual Studio Code is a trademark of Microsoft.
      </p>
    </main>
  );
}

function DownloadAction({ platform }: { platform: (typeof platforms)[number] }) {
  return (
    <a
      href={platform.href}
      data-os={platform.os}
      aria-label={`Download for ${platform.name}`}
      className="flex h-11 items-center gap-2 rounded-md border border-fg/25 px-4 font-medium whitespace-nowrap text-strong hover:bg-hover detected:order-first detected:border-accent detected:bg-accent detected:font-semibold detected:text-ink detected:hover:bg-accent-hover"
    >
      <Icon name={platform.icon} className="size-5 in-detected:hidden" />
      <Icon name="download" className="hidden size-5 in-detected:inline-block" />
      <span>
        <span className="hidden in-detected:inline">Download for </span>
        {platform.name}
      </span>
    </a>
  );
}
