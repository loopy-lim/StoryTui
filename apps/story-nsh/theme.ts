import { setTheme } from "nsh";
import type { Layout } from "./state";

export function applyTheme(layout: Layout | null) {
  const night =
    layout?.light === -1 ||
    (layout?.mode === "visual_novel" && layout.light === 0);
  const paper = !layout || layout.mode === "reader";
  const bg = night ? "#111419" : paper ? "#f6f5f0" : "#fafbf9";
  const fg = night ? "#f5f5f3" : paper ? "#292b29" : "#202a2c";
  const accent = night ? "#d7bba8" : "#255e68";
  const sub = night ? "#1c2229" : "#edf0ef";
  const rule = night ? "#34393f" : "#d9ddda";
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
    "muted-foreground": night ? "#b6bbc3" : "#5e6869",
    "surface-subtle": sub,
    "border-subtle": rule,
    border: rule,
    input: night ? "#535960" : "#bcc9ca",
    destructive: night ? "#ffaaa2" : "#a43b32",
    success: night ? "#84d3b6" : "#22674a",
    warning: night ? "#d7b39b" : "#834b3d",
  };
  setTheme({ cssVars: { light: vars, dark: vars, theme: { radius: "0rem" } } });
}
