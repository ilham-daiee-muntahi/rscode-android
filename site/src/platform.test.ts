import { expect, test } from "vitest";

import { platformOf } from "./platform";

test("platformOf names the desktop platform a download exists for", () => {
  expect(platformOf("Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36")).toBe(
    "windows",
  );
  expect(platformOf("Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36")).toBe("linux");
  expect(platformOf("Mozilla/5.0 (X11; Ubuntu; Linux x86_64; rv:140.0) Gecko/20100101")).toBe(
    "linux",
  );
  expect(platformOf("Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15")).toBe(
    "macos",
  );
});

test("platformOf falls back to macOS on a phone, Android's Linux included", () => {
  expect(platformOf("Mozilla/5.0 (Linux; Android 16; Pixel 9) AppleWebKit/537.36")).toBe("macos");
  expect(platformOf("Mozilla/5.0 (iPhone; CPU iPhone OS 19_0 like Mac OS X)")).toBe("macos");
});
