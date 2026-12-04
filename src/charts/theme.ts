const chartColors = {
  light: { text: "#1d2840", muted: "#606e84", border: "#e1e5ef" },
  dark: { text: "#eeeeee", muted: "#a8a8a8", border: "#343434" },
} as const;

/** 图表色，跟界面明暗用同一套变量 */
export interface ChartTheme {
  backgroundColor: string;
  textStyle: { color: string };
  title: { textStyle: { color: string } };
  legend: { textStyle: { color: string } };
  categoryAxis: AxisTheme;
  valueAxis: AxisTheme;
}

interface AxisTheme {
  axisLine: { lineStyle: { color: string } };
  axisLabel: { color: string };
  splitLine: { lineStyle: { color: string } };
}

/** 读取当前界面主题；另一套主题仍未激活时使用应用配色。 */
function token(name: string, dark: boolean, fallback: string): string {
  if (typeof document === "undefined" || !document.body) {
    return fallback;
  }
  if (document.documentElement.dataset.appearance !== (dark ? "dark" : "light")) {
    return fallback;
  }
  const value = getComputedStyle(document.body).getPropertyValue(name).trim();
  return value || fallback;
}

/**
 * 按当前界面生成图表主题
 *
 * @param dark 是否暗色
 * @returns 图表主题
 */
export function chartTheme(dark: boolean): ChartTheme {
  const fallback = dark ? chartColors.dark : chartColors.light;
  const text = token("--app-text", dark, fallback.text);
  const muted = token("--app-muted", dark, fallback.muted);
  const border = token("--app-border", dark, fallback.border);
  const axis: AxisTheme = {
    axisLine: { lineStyle: { color: border } },
    axisLabel: { color: muted },
    splitLine: { lineStyle: { color: border } },
  };
  return {
    backgroundColor: "transparent",
    textStyle: { color: text },
    title: { textStyle: { color: text } },
    legend: { textStyle: { color: muted } },
    categoryAxis: axis,
    valueAxis: axis,
  };
}
