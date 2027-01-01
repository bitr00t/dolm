import { mount } from 'svelte';
import App from './App.svelte';
import { tauriApi } from './lib/api';
import './app.css';

mount(App, { target: document.getElementById('app')!, props: { api: tauriApi } });
