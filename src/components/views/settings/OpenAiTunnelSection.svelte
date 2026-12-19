<script lang="ts">
    import { onMount, tick } from 'svelte';
    import { ArrowRight, KeyRound, RotateCw, Save } from '@lucide/svelte';
    import type { OpenAiTunnelStatus } from '../../../ipc/mcp';
    import { createI18n, type Language } from '../../../utils/i18n';

    let { language, onEnabledChange }: { language: Language; onEnabledChange: (enabled: boolean) => void } = $props();
    const { t } = $derived(createI18n(language));
    const fieldId = $props.id();
    const ipc = window.ipcRenderer;
    const setupSteps = [
        { label: 'openAiTunnel.createTunnel', url: 'https://platform.openai.com/settings/organization/tunnels' },
        { label: 'openAiTunnel.createApiKey', url: 'https://platform.openai.com/api-keys' },
        { label: 'openAiTunnel.addPlugin', url: 'https://chatgpt.com/plugins' },
    ];

    let status = $state.raw<OpenAiTunnelStatus>();
    let tunnelId = $state('');
    let apiKey = $state('');
    let replacingKey = $state(false);
    let keyInput: HTMLInputElement | undefined = $state();
    let loading = $state(false);
    let saving = $state(false);
    let loadError = $state('');
    let saveError = $state('');
    let draftRevision = 0;
    const dirty = $derived(tunnelId.trim() !== status?.tunnelId || Boolean(apiKey.trim()));
    const canSave = $derived(dirty && (!replacingKey || Boolean(apiKey.trim())));
    const canEnable = $derived(Boolean(status?.tunnelId) && status?.hasKey === true);
    const formatter = $derived(new Intl.DateTimeFormat(language === 'en' ? 'en' : 'ru', {
        dateStyle: 'short',
        timeStyle: 'medium',
    }));

    function updateStatus(next: OpenAiTunnelStatus) {
        status = next;
        onEnabledChange(next.enabled);
    }

    function setDraft(next: OpenAiTunnelStatus) {
        updateStatus(next);
        tunnelId = next.tunnelId;
        apiKey = '';
        replacingKey = false;
    }

    async function refresh() {
        if (loading || saving) return;
        loading = true;
        const revision = draftRevision;
        try {
            const next = await ipc.getOpenAiTunnel();
            if (revision !== draftRevision) return;
            if (!status) setDraft(next);
            else updateStatus(next);
            loadError = '';
        } catch (error) {
            if (revision === draftRevision) loadError = error instanceof Error ? error.message : t('openAiTunnel.loadError');
        } finally {
            loading = false;
        }
    }

    async function save(options: { enabled?: boolean; autoStart?: boolean } = {}) {
        if (!status || saving) return;
        const toggleOnly = options.enabled !== undefined || options.autoStart !== undefined;
        if (!toggleOnly && !canSave) return;
        draftRevision += 1;
        saving = true;
        saveError = '';
        try {
            const next = await ipc.saveOpenAiTunnel({
                tunnelId: toggleOnly ? status.tunnelId : tunnelId,
                apiKey: toggleOnly ? '' : apiKey,
                enabled: options.enabled ?? status.enabled,
                autoStart: options.autoStart ?? status.autoStart,
                forgetKey: false,
            });
            if (toggleOnly) updateStatus(next);
            else setDraft(next);
            loadError = '';
        } catch (error) {
            saveError = error instanceof Error ? error.message : t('openAiTunnel.saveError');
        } finally {
            saving = false;
        }
    }

    async function replaceKey() {
        replacingKey = true;
        await tick();
        keyInput?.focus();
    }

    function cancelReplacement() {
        apiKey = '';
        replacingKey = false;
        saveError = '';
    }

    onMount(() => {
        void refresh();
        const timer = window.setInterval(() => {
            if (status) void refresh();
        }, 2000);
        return () => window.clearInterval(timer);
    });
</script>

<section class="settings-section-page">
    <header class="settings-section-header">
        <h2 class="settings-section-title">{t('openAiTunnel.title')}</h2>
        <p class="settings-section-subtitle">{t('openAiTunnel.description')}</p>
        <ol class="setup-steps" aria-label={t('openAiTunnel.setupSteps')}>
            {#each setupSteps as step, index (step.url)}
                <li>
                    {#if index > 0}<ArrowRight size={16} aria-hidden="true" />{/if}
                    <button class="btn-secondary btn-about-action" type="button" onclick={() => ipc.openExternal(step.url)}>
                        {t(step.label)}
                    </button>
                </li>
            {/each}
        </ol>
        <p class="settings-section-subtitle">{t('openAiTunnel.setupCredentials')}</p>
        <p class="settings-section-subtitle">{t('openAiTunnel.chatGptAuth')}</p>
    </header>

    {#if status}
        {@const current = status}
        <form onsubmit={(event) => {
            event.preventDefault();
            void save();
        }}>
            <div class="settings-row">
                <div class="settings-label-container">
                    <label for={fieldId + '-enabled'}>{t('openAiTunnel.enable')}</label>
                    <div class="settings-description" role="status">
                        {t(!canEnable ? 'openAiTunnel.saveCredentials' : 'openAiTunnel.' + status.phase)}
                    </div>
                </div>
                <label class="ui-switch">
                    <input
                        id={fieldId + '-enabled'}
                        type="checkbox"
                        checked={current.enabled}
                        disabled={saving || (!canEnable && !current.enabled)}
                        onchange={(event) => {
                            const enabled = event.currentTarget.checked;
                            event.currentTarget.checked = current.enabled;
                            void save({ enabled });
                        }}
                    />
                    <span class="ui-slider"></span>
                </label>
            </div>
            <div class="settings-row">
                <div class="settings-label-container">
                    <label for={fieldId + '-auto-start'}>{t('openAiTunnel.autoStart')}</label>
                    <div class="settings-description">{t('openAiTunnel.autoStartDescription')}</div>
                </div>
                <label class="ui-switch">
                    <input
                        id={fieldId + '-auto-start'}
                        type="checkbox"
                        checked={current.autoStart}
                        disabled={saving || (!canEnable && !current.autoStart)}
                        onchange={(event) => {
                            const autoStart = event.currentTarget.checked;
                            event.currentTarget.checked = current.autoStart;
                            void save({ autoStart });
                        }}
                    />
                    <span class="ui-slider"></span>
                </label>
            </div>
            <div class="settings-row flex-column">
                <div class="settings-label-container">
                    <label for={fieldId + '-id'}>{t('openAiTunnel.id')}</label>
                    <input id={fieldId + '-id'} class="tunnel-input" bind:value={tunnelId} disabled={saving} spellcheck={false} autocomplete="off" />
                </div>
                <div class="settings-label-container">
                    {#if current.hasKey && !replacingKey}
                        <span class="settings-label">{t('openAiTunnel.key')}</span>
                        <div>
                            <button type="button" class="btn-secondary btn-about-action" disabled={saving} onclick={replaceKey}>
                                <KeyRound size={16} />
                                {t('openAiTunnel.replaceKey')}
                            </button>
                        </div>
                    {:else}
                        <label for={fieldId + '-key'}>{t('openAiTunnel.key')}</label>
                        <div class="tunnel-key-row">
                            <input
                                id={fieldId + '-key'}
                                class="tunnel-input"
                                type="password"
                                bind:this={keyInput}
                                bind:value={apiKey}
                                disabled={saving}
                                spellcheck={false}
                                autocomplete="off"
                            />
                            {#if replacingKey}
                                <button
                                    type="button"
                                    class="btn-secondary btn-about-action"
                                    disabled={saving}
                                    onclick={cancelReplacement}
                                >
                                    {t('common.cancel')}
                                </button>
                            {/if}
                        </div>
                    {/if}
                </div>
                <div class="settings-description">{t('openAiTunnel.access')}</div>
                <div>
                    <button class="btn-primary btn-about-action" type="submit" disabled={!canSave || saving}>
                        <Save size={16} />
                        {t('common.save')}
                    </button>
                </div>
            </div>
        </form>

        <div class="settings-row flex-column">
            <div class="settings-label-container">
                <h3>{t('openAiTunnel.log')}</h3>
                {#if !status.log.length}
                    <div class="settings-description">{t('openAiTunnel.emptyLog')}</div>
                {/if}
            </div>
            {#if status.log.length}
                <ul class="tunnel-log">
                    {#each status.log as entry (entry)}
                        <li>
                            <time datetime={new Date(entry.timestamp).toISOString()}>{formatter.format(entry.timestamp)}</time>
                            <span>{t('openAiTunnel.' + entry.event)}{entry.httpStatus ? ` (HTTP ${entry.httpStatus})` : ''}</span>
                            {#if entry.detail}<code>{entry.detail}</code>{/if}
                        </li>
                    {/each}
                </ul>
            {/if}
        </div>
    {:else if loadError}
        <div class="settings-row">
            <p class="settings-description" role="alert">{loadError}</p>
            <button type="button" class="btn-secondary btn-about-action" disabled={loading} onclick={refresh}>
                <RotateCw size={16} />
                {t('openAiTunnel.retry')}
            </button>
        </div>
    {:else}
        <p class="settings-description" role="status">{t('openAiTunnel.loading')}</p>
    {/if}
    {#if status && (loadError || saveError)}<p class="settings-description" role="alert">{saveError || loadError}</p>{/if}
</section>

<style>
    .setup-steps {
        display: flex;
        flex-wrap: wrap;
        align-items: center;
        gap: 8px;
        padding: 0;
        margin: 12px 0;
        list-style: none;
        color: var(--text-secondary);
    }

    .setup-steps li {
        display: flex;
        align-items: center;
        gap: 8px;
    }

    .tunnel-input {
        width: 100%;
        max-width: 400px;
        border: 1px solid var(--border);
        border-radius: 6px;
        padding: 8px 10px;
        background: var(--hover-surface);
        color: var(--text-color);
        font: inherit;
    }

    .tunnel-key-row {
        display: flex;
        gap: 8px;
    }

    .tunnel-key-row .tunnel-input {
        min-width: 0;
    }

    h3 {
        margin: 0;
        font-size: inherit;
    }

    .tunnel-log {
        max-height: 240px;
        overflow: auto;
        padding: 0;
        margin: 0;
        list-style: none;
        font-size: var(--font-size-base);
    }

    .tunnel-log li {
        display: flex;
        flex-wrap: wrap;
        align-items: baseline;
        gap: 4px 12px;
        padding: 6px 0;
    }

    .tunnel-log :is(time, code) {
        color: var(--text-secondary);
        font-variant-numeric: tabular-nums;
    }
</style>
