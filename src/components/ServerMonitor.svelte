<script lang="ts">
    import { Activity, ArrowDown, ArrowUp, Cpu, HardDrive, MemoryStick } from '@lucide/svelte';
    import type { MonitorSample } from '../ipc/renderer-api';
    import { formatSize } from '../utils';
    import { createI18n } from '../utils/i18n';
    import type { Language } from '../utils/translations';

    let { id, language }: { id: string; language: Language } = $props();
    const { t } = $derived(createI18n(language));
    let current = $state.raw<MonitorSample | null>(null);
    let previous = $state.raw<MonitorSample | null>(null);
    let unavailable = $state(false);

    $effect(() => {
        const connection = id;
        let stopped = false;
        let timer: number;
        let last: MonitorSample | null = null;

        async function poll() {
            const sample = await window.ipcRenderer.sshMonitor(connection).catch(() => null);
            if (stopped) return;
            previous = last;
            current = sample;
            unavailable = !sample;
            timer = window.setTimeout(poll, !sample ? 30000 : last ? 3000 : 1000);
            last = sample;
        }

        void poll();
        return () => {
            stopped = true;
            window.clearTimeout(timer);
        };
    });

    const cpu = $derived.by(() => {
        if (!current || !previous || current.total <= previous.total || current.idle < previous.idle) return '—';
        const idle = (current.idle - previous.idle) / (current.total - previous.total);
        return Math.max(0, 100 - idle * 100).toFixed(1) + '%';
    });

    function gigabytes(kib: number) {
        return t('terminal.monitorGb', { size: (kib / 1024 ** 2).toFixed(2) });
    }

    function speed(key: 'rx' | 'tx') {
        if (!current || !previous || current.uptime <= previous.uptime || current[key] < previous[key]) return '—';
        const bytes = (current[key] - previous[key]) * 1000 / (current.uptime - previous.uptime);
        return t('terminal.monitorSpeed', { size: formatSize(Math.round(bytes)) });
    }
</script>

<div class="monitor">
    {#if current}
        <span><Cpu size={14} /> CPU <b>{cpu}</b></span>
        <span><MemoryStick size={14} /> RAM
            <b>{formatSize((current.ram - current.available) * 1024)} / {formatSize(current.ram * 1024)}</b>
        </span>
        <span><HardDrive size={14} /> {t('terminal.monitorDisk')} /
            {#if current.disk}
                <b>{gigabytes(current.disk.used)} / {gigabytes(current.disk.total)}</b>
                ({current.disk.percent}%)
            {:else}
                <b>—</b>
            {/if}
        </span>
        <span title={t('terminal.monitorIn')}><ArrowDown size={14} /><b>{speed('rx')}</b></span>
        <span title={t('terminal.monitorOut')}><ArrowUp size={14} /><b>{speed('tx')}</b></span>
    {:else}
        <span><Activity size={14} />{unavailable ? t('terminal.monitorError') : t('terminal.monitorLoading')}</span>
    {/if}
</div>

<style>
    .monitor {
        display: flex;
        flex: none;
        flex-wrap: wrap;
        gap: 5px 20px;
        padding: 7px 15px;
        border-top: 1px solid var(--border);
        background: var(--bg-color);
        color: var(--text-secondary);
        font-size: 12px;
        font-variant-numeric: tabular-nums;
    }

    span {
        display: inline-flex;
        align-items: center;
        gap: 6px;
    }

    b {
        color: var(--text-color);
        font-weight: 500;
        white-space: nowrap;
    }

    .monitor :global(svg) {
        color: var(--accent);
    }
</style>
