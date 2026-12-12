import { mount } from 'svelte'
import App from './App.svelte'
import { mail } from './lib/state.svelte'
import { mock } from './lib/mock'

mount(App, { target: document.getElementById('app')! })

// Expose the state to tests and the dev tools.
if (import.meta.env.DEV) {
  const w = window as unknown as { mail: typeof mail; mockEmit: typeof mock.emit }
  w.mail = mail
  w.mockEmit = mock.emit
}
