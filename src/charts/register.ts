import { BarChart, LineChart, PieChart } from "echarts/charts";
import { GridComponent, LegendComponent, TitleComponent, TooltipComponent } from "echarts/components";
import { registerTheme, use } from "echarts/core";
import { CanvasRenderer } from "echarts/renderers";
import { chartTheme } from "./theme";

use([
  CanvasRenderer,
  BarChart,
  LineChart,
  PieChart,
  GridComponent,
  TooltipComponent,
  LegendComponent,
  TitleComponent,
]);

registerTheme("app-light", chartTheme(false));
registerTheme("app-dark", chartTheme(true));

/** 映射明暗主题到图表的已注册主题。 */
export function chartThemeName(dark: boolean): "app-dark" | "app-light" {
  return dark ? "app-dark" : "app-light";
}
