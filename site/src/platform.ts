// Self-contained: __root.tsx inlines this function's source into the page head.
export function platformOf(userAgent: string) {
  if (userAgent.includes("Windows")) return "windows";
  if (userAgent.includes("Android")) return "macos";
  if (userAgent.includes("Linux") || userAgent.includes("X11")) return "linux";
  return "macos";
}
