import { mount } from '@vue/test-utils'
import { describe, expect, it } from 'vitest'
import { brands } from '../src/brands'
import VoiceSettings from '../src/components/VoiceSettings.vue'
import { grouped } from '../src/providers'
import { mockApi, view } from './fixtures'

const voice = (over = {}) => mount(VoiceSettings, { props: { api: mockApi().api, view: view({}, over) } })

describe('hands-free', () => {
  it('is off until it is turned on, and says who else is heard', async () => {
    const w = voice()
    const row = w.get('[data-testid="hands-free"]')
    expect(row.attributes('aria-checked')).toBe('false')
    expect(row.text()).toContain('Other voices nearby are heard too')
    await row.trigger('click')
    expect(w.emitted('set')![0]).toEqual([{ hands_free: true }])
    w.unmount()
  })
  it('says why it does nothing while answers are spoken', () => {
    const w = voice({ hands_free: true, voice_on: true })
    expect(w.get('[data-testid="hands-free"]').text()).toContain('hear itself')
    w.unmount()
  })
})

describe('MiniMax', () => {
  it('has a mark and stands with the providers that need a key', () => {
    const minimax = { id: 'minimax', name: 'MiniMax', vendor: 'minimax', key_account: 'MINIMAX_API_KEY', default_model: 'MiniMax-M3', key_page: null }
    const local = { id: 'local', name: 'Local', vendor: 'ollama', key_account: null, default_model: 'q', key_page: null }
    expect(grouped([local, minimax])[0]!.list.map((p) => p.id)).toEqual(['minimax'])
    expect(brands.minimax).toContain('<path')
  })
})
