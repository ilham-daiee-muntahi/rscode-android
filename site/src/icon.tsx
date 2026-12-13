import download from "@vscode/codicons/src/icons/download.svg";
import terminalLinux from "@vscode/codicons/src/icons/terminal-linux.svg";

import apple from "./icons/apple.svg";
import windows from "./icons/windows.svg";

const icons = { apple, windows, download, "terminal-linux": terminalLinux };

export function Icon({ name, className = "" }: { name: keyof typeof icons; className?: string }) {
  return (
    <span
      aria-hidden
      className={`icon ${className}`}
      style={{ maskImage: `url("${icons[name]}")` }}
    />
  );
}
