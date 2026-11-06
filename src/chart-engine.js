import * as echarts from 'echarts/core';
import { CandlestickChart, LineChart } from 'echarts/charts';
import { DataZoomComponent, GraphicComponent, GridComponent, MarkLineComponent, MarkPointComponent, TooltipComponent } from 'echarts/components';
import { CanvasRenderer } from 'echarts/renderers';

echarts.use([CandlestickChart, LineChart, DataZoomComponent, GraphicComponent, GridComponent,
  MarkLineComponent, MarkPointComponent, TooltipComponent, CanvasRenderer]);

export default echarts;
