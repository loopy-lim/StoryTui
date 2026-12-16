import { setTheme } from "nsh";
import type { Layout } from "./state";

export function applyTheme(layout: Layout | null) {
  const cinema = layout?.mode === "visual_novel",
    chat = layout?.mode === "chat";
  const night = layout?.light === -1 || (cinema && layout?.light === 0);
  const bg = night
    ? chat
      ? "#121825"
      : cinema
        ? "#0b0d13"
        : "#191817"
    : chat
      ? "#ffffff"
      : cinema
        ? "#eeeeef"
        : "#f4efe6";
  const fg = night ? "#faf7f1" : chat ? "#202942" : "#28231e";
  const accent = night
    ? chat
      ? "#a7baff"
      : "#edbd7c"
    : chat
      ? "#334ecc"
      : "#a23821";
  const sub = night
    ? chat
      ? "#1c2639"
      : "#181b23"
    : chat
      ? "#eff2fa"
      : "#eee7db";
  const vars = {
    background: bg,
    foreground: fg,
    primary: accent,
    "primary-foreground": night ? "#151617" : "#ffffff",
    ring: accent,
    card: bg,
    "card-foreground": fg,
    secondary: sub,
    "secondary-foreground": fg,
    accent: sub,
    "accent-foreground": fg,
    muted: sub,
    "muted-foreground": night ? "#bdbab6" : chat ? "#596681" : "#6c6259",
    "surface-subtle": sub,
    "border-subtle": night ? "#353841" : "#e2ded6",
    border: night ? "#393c44" : "#d7d4cf",
    input: night ? "#555865" : "#c6c4c1",
    destructive: night ? "#ff9385" : "#ac342a",
    success: night ? "#84d3b6" : "#22674a",
    warning: night ? "#efb36f" : "#935417",
  };
  setTheme({
    cssVars: { light: vars, dark: vars, theme: { radius: "0.5rem" } },
  });
}
