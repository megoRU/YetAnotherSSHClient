<script lang="ts">
    import { onMount, untrack } from 'svelte';
    import type { AppConfig, ServerCategory } from '../../types';
    import { createI18n } from '../../utils/i18n';

    let { config, category, deleting, onConfirm, onCancel }: {
        config: AppConfig;
        category?: ServerCategory;
        deleting: boolean;
        onConfirm: (name: string) => void;
        onCancel: () => void;
    } = $props();

    const { t } = $derived(createI18n(config.language));
    const title = $derived(t(deleting ? 'home.deleteCategory' : category ? 'home.renameCategory' : 'home.newCategory'));
    let dialog: HTMLDialogElement;
    let input = $state<HTMLInputElement>();
    let name = $state(untrack(() => category?.name ?? ''));
    const normalized = $derived(name.trim().toLowerCase());
    const duplicate = $derived(!deleting && (
        normalized === t('home.uncategorized').toLowerCase() ||
        config.serverCategories?.some((item) => item.id !== category?.id && item.name.toLowerCase() === normalized)
    ));

    onMount(() => {
        dialog.showModal();
        input?.select();
    });
</script>

<dialog bind:this={dialog} class="modal-content" aria-label={title} oncancel={onCancel}>
    <form onsubmit={(e) => {
        e.preventDefault();
        if (deleting || (normalized && !duplicate)) onConfirm(name.trim());
    }}>
        <h2>{title}</h2>
        {#if deleting}
            <p>{t('home.confirmDelete', { name })}</p>
        {:else}
            <input
                bind:this={input}
                bind:value={name}
                placeholder={t('home.categoryName')}
                aria-label={t('home.categoryName')}
                aria-invalid={!!duplicate}
                maxlength="80"
                autocomplete="off"
            />
            {#if duplicate}<span role="alert">{t('home.duplicateCategory')}</span>{/if}
        {/if}
        <footer>
            <button type="button" class="btn-secondary" onclick={onCancel}>{t('common.cancel')}</button>
            <button type="submit" class={deleting ? 'btn-danger' : 'btn-primary'} disabled={!deleting && (!normalized || duplicate)}>
                {t(deleting ? 'common.delete' : 'common.save')}
            </button>
        </footer>
    </form>
</dialog>

<style>
    dialog.modal-content {
        position: fixed;
        margin: auto;
        padding: 24px;
        max-width: 420px;
        color: var(--text-primary);
    }
    dialog::backdrop { background: rgb(0 0 0 / 45%); backdrop-filter: blur(4px); }
    h2 { font-size: 1.25rem; margin: 0 0 18px; }
    p { overflow-wrap: anywhere; line-height: 1.55; }
    input { width: 100%; padding: 10px 12px; color: inherit; background: var(--background); }
    span { display: block; margin-top: 8px; color: var(--danger, #ef4444); }
    footer { display: flex; justify-content: flex-end; gap: 10px; margin-top: 22px; }
    button { padding: 9px 16px; }
    button.btn-danger { transition: background-color 0.2s ease; }
    button.btn-danger:hover:not(:disabled) { background-color: #dc2626 !important; }
</style>
