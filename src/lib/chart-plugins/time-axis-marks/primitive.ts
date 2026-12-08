import type {
  IChartApi,
  ISeriesPrimitiveAxisView,
  Time,
} from "lightweight-charts";
import { PluginBase } from "../plugin-base";
import { selectTimeAxisMarks } from "./marks";

class MarkView implements ISeriesPrimitiveAxisView {
  constructor(
    private readonly x: number,
    private readonly label: string,
    private readonly color: string,
  ) {}

  coordinate(): number {
    return this.x;
  }

  text(): string {
    return this.label;
  }

  textColor(): string {
    return this.color;
  }

  backColor(): string {
    return "";
  }
}

/**
 * Time-axis labels at a fixed minute step.
 *
 * The library picks tick marks from the bar spacing, so a step preference
 * cannot be applied through its options. This primitive draws the labels the
 * user asked for; the chart's own labels are blanked (their grid lines stay).
 */
export class TimeAxisMarks extends PluginBase {
  private stepMinutes = 0;
  private timeZone = "UTC";
  private textColorValue = "#787b86";
  private views: ISeriesPrimitiveAxisView[] = [];
  private readonly onRangeChange = () => this.rebuild(false);

  attached(params: Parameters<PluginBase["attached"]>[0]): void {
    super.attached(params);
    this.chart.timeScale().subscribeVisibleTimeRangeChange(this.onRangeChange);
    this.rebuild(false);
  }

  detached(): void {
    this.chart.timeScale().unsubscribeVisibleTimeRangeChange(this.onRangeChange);
    super.detached();
  }

  setStepMinutes(minutes: number): void {
    this.stepMinutes = minutes;
    this.rebuild(true);
  }

  setTimeZone(timeZone: string): void {
    this.timeZone = timeZone;
    this.rebuild(true);
  }

  setTextColor(color: string): void {
    this.textColorValue = color;
    this.rebuild(true);
  }

  updateAllViews(): void {
    this.rebuild(false);
  }

  timeAxisViews(): readonly ISeriesPrimitiveAxisView[] {
    return this.views;
  }

  /**
   * `notify` is false inside the render cycle (updateAllViews / range events),
   * where requesting another full update would loop.
   */
  private rebuild(notify: boolean): void {
    const chart: IChartApi | undefined = this.chart;
    if (!chart) return;
    const scale = chart.timeScale();
    const range = scale.getVisibleRange();
    if (this.stepMinutes <= 0 || !range) {
      this.views = [];
    } else {
      this.views = selectTimeAxisMarks(
        Number(range.from),
        Number(range.to),
        scale.width(),
        this.stepMinutes,
        undefined,
        this.timeZone,
      )
        .map((mark) => {
          const x = scale.timeToCoordinate(mark.time as Time);
          return x === null ? null : new MarkView(x, mark.label, this.textColorValue);
        })
        .filter((view): view is MarkView => view !== null);
    }
    if (notify) this.requestUpdate();
  }
}
