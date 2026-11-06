import { createApp } from 'vue';
import { Aside, Button, ConfigProvider, Content, Header, Layout, Space } from 'tdesign-vue-next';
import 'tdesign-vue-next/es/style/index.css';
import './manager.css';
import './manager-vue.css';
import './manager-desktop.css';
import './ai.css';
import './notifications.css';
import './manager-night.css';
import './price-alerts.css';
import './chart-header.css';
import App from './manager-app.vue';

const app = createApp(App);
for (const component of [Aside, Button, ConfigProvider, Content, Header, Layout, Space]) {
  app.use(component);
}
app.mount('#app');
