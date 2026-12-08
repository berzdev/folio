<script lang="ts">
  import Modal from './Modal.svelte';
  import { t } from '../lib/i18n.svelte';

  let { onClose }: { onClose: () => void } = $props();

  const rows: [string[], Parameters<typeof t>[0]][] = $derived([
    [[t('key.space')], 'shortcuts.capture'],
    [['A'], 'shortcuts.auto'],
    [['⌫'], 'shortcuts.deleteLast'],
    [['←', '→'], 'shortcuts.nav'],
    [['R'], 'shortcuts.rotate'],
    [[t('key.esc')], 'shortcuts.close'],
    [['?'], 'shortcuts.help'],
  ]);
</script>

<Modal title={t('shortcuts.title')} {onClose} width="420px">
  <ul>
    {#each rows as [keys, label]}
      <li>
        <span>{t(label)}</span>
        <span class="keys">{#each keys as k}<kbd>{k}</kbd>{/each}</span>
      </li>
    {/each}
  </ul>
</Modal>

<style>
  ul { list-style: none; margin: 0; padding: 10px 20px 20px; }
  li { display: flex; justify-content: space-between; align-items: center; padding: 9px 0; border-bottom: 1px solid var(--line); }
  li:last-child { border-bottom: none; }
  .keys { display: flex; gap: 4px; }
</style>
