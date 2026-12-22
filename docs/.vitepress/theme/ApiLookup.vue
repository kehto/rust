<script setup>
import { computed, onMounted, ref, shallowRef, watch } from 'vue'
import { withBase } from 'vitepress'

const index = shallowRef()
const failed = ref(false)
const search = ref('')
const entry = ref('')
const kind = ref('')
const pageSize = 12
const limit = ref(pageSize)
const entries = computed(() => [...new Set(index.value.rows.map(row => row.entry))])
const notes = computed(() => {
  const byName = new Map()
  for (const note of index.value.notes) {
    for (const name of note.names) byName.set(note.entry + '/' + name, note.disposition)
  }
  return byName
})

const results = computed(() => {
  const words = search.value.toLowerCase().trim().split(/\s+/)
  const scope = index.value.rows.filter(row =>
    (!entry.value || row.entry === entry.value) && (!kind.value || row.kind === kind.value))
  const direct = scope.filter(row => {
    const names = ['@kehto/' + row.entry, row.name, row.candidate?.path, row.binding]
    const text = names.join(' ').toLowerCase()
    return words.every(word => text.includes(word))
  })
  if (direct.length) return direct
  return scope.filter(row => {
    const note = notes.value.get(row.entry + '/' + row.name)
    if (!note) return false
    const text = ['@kehto/' + row.entry, row.name, note].join(' ').toLowerCase()
    return words.every(word => text.includes(word))
  })
})
watch([search, entry, kind], () => { limit.value = pageSize })

onMounted(async () => {
  try {
    const response = await fetch(withBase('/api/web-index.json'))
    if (!response.ok) throw new Error(String(response.status))
    index.value = await response.json()
  } catch {
    failed.value = true
  }
})
</script>

<template>
  <div class="lookup">
    <p v-if="failed" role="alert">
      The API index is unavailable. For a local preview, run <code>scripts/docs.sh</code>
      and <code>npm --prefix docs run preview</code>.
    </p>
    <p v-else-if="!index" role="status">Loading declarations…</p>
    <template v-else>
      <div class="filters">
        <label>API name
          <input v-model="search" type="search" spellcheck="false" placeholder="createShellBridge" />
        </label>
        <label>Web package
          <select v-model="entry">
            <option value="">All packages</option>
            <option v-for="item in entries" :key="item" :value="item">{{ item }}</option>
          </select>
        </label>
        <label>Kind
          <select v-model="kind">
            <option value="">All kinds</option>
            <option>Function</option>
            <option>Member</option>
            <option>Value</option>
            <option>Type</option>
          </select>
        </label>
      </div>
      <p role="status" class="count">
        <template v-if="results.length">
          Showing {{ Math.min(limit, results.length) }} of {{ results.length }}
          {{ results.length === 1 ? 'declaration' : 'declarations' }}
        </template>
        <template v-else>No matches. Try a shorter name or clear a filter.</template>
      </p>
      <article v-for="row in results.slice(0, limit)" :key="[row.entry, row.kind, row.name].join('/')">
        <div class="source">@kehto/{{ row.entry }} · {{ row.kind }}</div>
        <div class="mapping">
          <strong>{{ row.name }}</strong>
          <a v-if="row.candidate" :href="withBase(row.candidate.href)" target="_self">{{ row.candidate.path }}</a>
          <span v-else-if="row.binding">{{ row.binding }}</span>
          <span v-else class="missing">No direct match</span>
        </div>
        <p v-if="notes.has(row.entry + '/' + row.name)" class="note">
          {{ notes.get(row.entry + '/' + row.name) }}
        </p>
        <details v-if="['Function', 'Member'].includes(row.kind)">
          <summary>{{ row.candidate ? 'Compare signatures' : 'Web signature' }}</summary>
          <code>{{ row.declaration }}</code>
          <code v-if="row.candidate">{{ row.candidate.signature }}</code>
        </details>
      </article>
      <button v-if="results.length > limit" type="button" @click="limit += pageSize">Show more</button>
    </template>
  </div>
</template>

<style scoped>
.lookup { margin: 24px 0; }
.filters {
  display: grid;
  grid-template-columns: minmax(0, 1.5fr) minmax(0, 1.1fr) minmax(0, .9fr);
  gap: 12px;
}
label, .source, .count { font-size: 13px; color: var(--vp-c-text-2); }
label { font-weight: 600; }
input, select, button {
  display: block;
  min-height: 42px;
  padding: 7px 10px;
  border: 1px solid var(--vp-c-border);
  border-radius: 6px;
  background: var(--vp-c-bg);
  color: var(--vp-c-text-1);
  font-size: 15px;
}
input, select { width: 100%; font-weight: 400; margin-top: 4px; }
select { appearance: auto; }
:is(input, select, button, summary):focus-visible { outline: 2px solid var(--vp-c-brand-1); outline-offset: 2px; }
article { padding: 14px 0; border-top: 1px solid var(--vp-c-divider); }
.mapping { display: grid; gap: 3px; margin: 5px 0; font-family: var(--vp-font-family-mono); font-size: 14px; }
.mapping, .note, code { overflow-wrap: anywhere; }
.missing { font-family: var(--vp-font-family-base); color: var(--vp-c-text-2); }
.note { margin: 8px 0; font-size: 14px; }
summary { cursor: pointer; font-size: 14px; color: var(--vp-c-text-2); }
details code { display: block; margin-top: 8px; padding: 10px 12px; line-height: 1.65; }
button { margin: 12px auto; padding-inline: 20px; color: var(--vp-c-brand-1); font-weight: 600; }
button:hover { background: var(--vp-c-brand-soft); }
@media (max-width: 620px) {
  .filters { grid-template-columns: minmax(0, 1.4fr) minmax(0, 1fr); }
  .filters label:first-child { grid-column: 1 / -1; }
}
</style>
