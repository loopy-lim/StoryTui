import { platform, windowSize } from "nsh";

export function tablet() {
  const { width, height } = windowSize();
  return (
    width >= 760 &&
    (platform.idiom === "pad" || (width >= 960 && height >= 600))
  );
}

export function landscape() {
  const { width, height } = windowSize();
  return tablet() && width >= 1140 && width > height;
}
