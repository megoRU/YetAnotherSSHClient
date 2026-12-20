<script module lang="ts">
    import { Plus, Search, LayoutGrid, LayoutList, Rows2, FolderPlus, Folder, ChevronRight, Pencil, Trash2 } from '@lucide/svelte';
    import { slide } from 'svelte/transition';
    import type { SSHConfig, AppConfig, Tab, ServerCategory } from '../../types';
    import { generateId } from '../../utils';
    import { createI18n } from '../../utils/i18n';
    import { groupServers, moveServer, sameServer, type ServerGroup } from '../../utils/serverGroups';
    import { useServerReorder } from '../../hooks/useServerReorder.svelte';
    import ServerCard from './ServerCard.svelte';
    import CategoryDialog from '../modals/CategoryDialog.svelte';

    interface HomeViewProps {
        config: AppConfig;
        setConfig: (config: AppConfig | ((prev: AppConfig | null) => AppConfig | null)) => void;
        addTab: (type: Tab['type'], title: string, config?: SSHConfig, subType?: string) => void;
        onContextMenu: (e: MouseEvent, fav: SSHConfig) => void;
        searchQuery: string;
        setSearchQuery: (query: string) => void;
    }

    const layouts = [
        { size: 'standard', icon: LayoutGrid, label: 'settings.serverCardSizeStandard' },
        { size: 'medium', icon: LayoutList, label: 'settings.serverCardSizeMedium' },
        { size: 'compact', icon: Rows2, label: 'settings.serverCardSizeCompact' },
    ] as const;
</script>

<script lang="ts">
    let { config, setConfig, addTab, onContextMenu, searchQuery, setSearchQuery }: HomeViewProps = $props();
    const { t } = $derived(createI18n(config.language));
    const reducedMotion = window.matchMedia('(prefers-reduced-motion: reduce)');
    const size = $derived(config.serverCardSize || 'standard');
    const categories = $derived(config.serverCategories ?? []);
    const query = $derived(searchQuery.trim().toLowerCase());
    const groups = $derived(groupServers(config, query, t('home.uncategorized')));
    const count = $derived(groups.reduce((sum, group) => sum + group.servers.length, 0));
    const handleAddServer = () => addTab('connection', t('tabs.connection'));
    let dialog = $state.raw<{ category?: ServerCategory; deleting: boolean } | null>(null);
    let collapsedResults = $state.raw<string[]>([]);

    function confirmCategory(name: string) {
        if (!dialog) return;
        const { category, deleting } = dialog;
        if (!category) {
            const created = { id: generateId(), name, collapsed: false };
            setConfig({ ...config, serverCategories: [...categories, created] });
            setSearchQuery('');
        } else if (deleting) {
            setConfig({
                ...config,
                serverCategories: categories.filter((item) => item.id !== category.id),
                uncategorizedCollapsed: false,
                favorites: config.favorites.map((server) =>
                    server.categoryId === category.id ? { ...server, categoryId: undefined } : server),
            });
        } else {
            setConfig({
                ...config,
                serverCategories: categories.map((item) => item.id === category.id ? { ...item, name } : item),
            });
        }
        dialog = null;
    }

    function toggleGroup(group: ServerGroup) {
        if (query) {
            collapsedResults = collapsedResults.includes(group.id)
                ? collapsedResults.filter((id) => id !== group.id)
                : [...collapsedResults, group.id];
        } else if (group.id) {
            setConfig({
                ...config,
                serverCategories: categories.map((item) =>
                    item.id === group.id ? { ...item, collapsed: !item.collapsed } : item),
            });
        } else {
            setConfig({ ...config, uncategorizedCollapsed: !group.collapsed });
        }
    }

    const reorder = useServerReorder((source, target) => {
        const group = groups.find((item) => item.id === target.groupId);
        if (group) setConfig(moveServer(config, source, group, target.index));
    });

    function slots(group: ServerGroup) {
        const drag = reorder.preview;
        const target = drag?.target;
        if (!drag || !target || target.groupId !== group.id || target.header) {
            return { items: group.servers, placeholder: -1 };
        }
        // Не увеличиваем высоту соседней секции при проходе над ней.
        // Иначе следующий заголовок уезжает из-под мыши на целый ряд.
        const from = group.servers.findIndex((server) => sameServer(server, drag.source));
        if (from < 0) return { items: group.servers, placeholder: target.index };
        const items = [...group.servers];
        const [moved] = items.splice(from, 1);
        const placeholder = Math.min(target.index, items.length);
        items.splice(placeholder, 0, moved);
        return { items, placeholder };
    }
</script>

<div
    class="home"
    bind:this={reorder.containerRef.current}
    onpointerdowncapture={reorder.resetClickSuppression}
    onclickcapture={reorder.suppressDragClick}
>
    <div class="content">
        <header>
            <h1 class="text-title">{t(count === 1 ? 'home.server' : 'home.servers')}</h1>
            <div class="layouts">
                {#each layouts as { size: value, icon: Icon, label } (value)}
                    <button class="plain-button" aria-label={t(label)} aria-pressed={size === value}
                        onclick={() => setConfig({ ...config, serverCardSize: value })}>
                        <Icon size={16} />
                    </button>
                {/each}
            </div>
            <label class="search">
                <Search size={16} />
                <input type="text" placeholder={t('common.search')} aria-label={t('common.search')}
                    value={searchQuery} oninput={(e) => {
                        collapsedResults = [];
                        setSearchQuery(e.currentTarget.value);
                    }} />
            </label>
            <button class="btn-secondary" onclick={() => dialog = { deleting: false }}
                title={t('home.newCategory')} aria-label={t('home.newCategory')}>
                <FolderPlus size={18} />
                <span>{t('home.category')}</span>
            </button>
            <button class="btn-primary" onclick={handleAddServer}>
                <Plus size={18} />
                {t('home.addServer')}
            </button>
        </header>

        {#each groups as group (group.id)}
            {@const collapsed = query ? collapsedResults.includes(group.id) : group.collapsed}
            {@const targeted = reorder.preview?.target?.groupId === group.id}
            <section data-server-group={group.id} data-count={group.servers.length}>
                {#if categories.length}
                    <div class="group-header" data-group-header
                        class:targeted={targeted && (collapsed || (group.servers.length > 0 && reorder.preview?.target?.header))}>
                        <button class="plain-button toggle" aria-expanded={!collapsed} onclick={() => toggleGroup(group)}>
                            <ChevronRight class="chevron" size={16} />
                            <Folder size={17} color={group.id ? 'var(--accent)' : 'var(--text-secondary)'} />
                            <span class="name">{group.name}</span>
                            <span class="count">{group.servers.length}</span>
                        </button>
                        {#if group.id}
                            <button class="plain-button action" aria-label={t('home.renameCategory')}
                                title={t('home.renameCategory')} onclick={() => dialog = { category: group, deleting: false }}>
                                <Pencil size={15} />
                            </button>
                            <button class="plain-button action delete" aria-label={t('home.deleteCategory')}
                                title={t('home.deleteCategory')} onclick={() => dialog = { category: group, deleting: true }}>
                                <Trash2 size={15} />
                            </button>
                        {/if}
                    </div>
                {/if}
                {#if !collapsed}
                    <div class="group-content" transition:slide={{ duration: reducedMotion.matches ? 0 : 160 }}>
                        {#if !group.servers.length && group.id}
                            <div class="empty" class:targeted>
                                <FolderPlus size={18} /> {t('home.dropHere')}
                            </div>
                        {:else}
                            {@const layout = slots(group)}
                            <div class="grid {size}" data-server-grid>
                                {#each layout.items as fav, i (fav.id || fav)}
                                    <ServerCard
                                        {fav}
                                        {size}
                                        placeholder={i === layout.placeholder}
                                        moving={!!reorder.preview && sameServer(fav, reorder.preview.source)}
                                        onClick={() => addTab('ssh', fav.name || fav.host, fav)}
                                        onContextMenu={(e) => onContextMenu(e, fav)}
                                        onPointerDown={(e) => reorder.startDrag(e, fav)}
                                    />
                                {/each}
                                {#if layout.placeholder === layout.items.length}
                                    <div class="server-card {size} targeted" aria-hidden="true"></div>
                                {:else if !group.id}
                                    <button class="plain-button server-card add-card {size}" onclick={handleAddServer}>
                                        <span class="add-icon-circle"><Plus size={size === 'compact' ? 20 : size === 'medium' ? 22 : 26} /></span>
                                        <span class="text-card-title">{t('home.addServer')}</span>
                                    </button>
                                {/if}
                            </div>
                        {/if}
                    </div>
                {/if}
            </section>
        {:else}
            <p class="empty">{t('home.noResults')}</p>
        {/each}
    </div>
</div>

{#if dialog}
    <CategoryDialog {config} category={dialog.category} deleting={dialog.deleting}
        onConfirm={confirmCategory} onCancel={() => dialog = null} />
{/if}

<style>
    .home {
        height: 100%;
        overflow-y: auto;
        overflow-anchor: none;
        background: var(--background);
        user-select: none;
        container-type: inline-size;
    }
    .content { max-width: 1280px; margin: 0 auto; padding: 32px 40px 40px; }
    header, .layouts, header button, .search, .group-header, .toggle, .action, .empty, .add-icon-circle {
        display: flex;
        align-items: center;
    }
    header { gap: 12px; margin-bottom: 14px; flex-wrap: wrap; }
    h1 { margin: 0 auto 0 0; }
    header > button, .layouts, .search { height: 36px; margin: 0; }
    header button { gap: 8px; padding: 0 15px; font-size: 1rem; }
    .layouts, .search {
        border-radius: 8px;
        background: var(--surface);
        border: 1px solid var(--border);
        color: var(--text-secondary);
    }
    .layouts { gap: 2px; padding: 2px; }
    .layouts button { height: 30px; width: 32px; justify-content: center; padding: 0; border-radius: 6px; }
    .layouts button:hover, .action:hover, .layouts [aria-pressed='true'] {
        background: var(--hover-surface);
        color: var(--accent);
    }
    .search { flex: 1 1 120px; max-width: 300px; padding: 0 12px; gap: 8px; }
    .search:focus-within { border-color: var(--accent); }
    .search input {
        width: 0;
        flex: 1;
        font-size: 1rem;
        border: 0;
        color: var(--text-primary);
        background: transparent;
        box-shadow: none;
    }
    section { padding: 12px 0; }
    .group-header { gap: 4px; border-radius: 8px; }
    .group-header + .group-content { padding-top: 14px; }
    .toggle {
        min-width: 0;
        flex: 1;
        gap: 10px;
        height: 32px;
        color: var(--text-primary);
        font-weight: 600;
    }
    .toggle::after { content: ''; height: 1px; background: var(--border); flex: 1; margin: 0 8px; }
    .toggle :global(svg) { flex-shrink: 0; }
    .toggle :global(.chevron) { color: var(--text-secondary); transition: transform 160ms ease; }
    .toggle[aria-expanded='true'] :global(.chevron) { transform: rotate(90deg); }
    .toggle:hover { color: var(--accent); }
    .name { white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
    .count {
        padding: 2px 8px;
        border-radius: 12px;
        background: var(--hover-surface);
        color: var(--text-secondary);
        font-size: var(--ui-font-size-sm);
    }
    .action { width: 30px; height: 30px; justify-content: center; border-radius: 7px; color: var(--text-secondary); }
    .action.delete:hover { color: var(--danger, #ef4444); }
    .empty {
        justify-content: center;
        gap: 10px;
        color: var(--text-secondary);
        min-height: 68px;
        border: 1px dashed var(--border);
        border-radius: 12px;
    }
    .grid {
        display: grid;
        grid-template-columns: repeat(auto-fill, minmax(min(100%, var(--card-width)), 1fr));
        grid-auto-rows: 1fr;
    }
    .grid.standard { --card-width: 280px; --circle: 52px; gap: 24px; }
    .grid.medium { --card-width: 320px; --circle: 40px; gap: 16px; }
    .grid.compact { --card-width: 240px; --circle: 28px; gap: 12px; }
    .targeted {
        outline: 2px dashed var(--accent);
        outline-offset: -2px;
        background: color-mix(in srgb, var(--accent) 10%, transparent);
        border-color: transparent;
        box-shadow: none;
    }
    .add-card { color: var(--text-secondary); background: transparent; border-style: dashed; }
    .add-card .text-card-title { color: inherit; font-size: 1.05em; }
    .add-card.standard .text-card-title { font-size: 1.18em; }
    .add-icon-circle {
        width: var(--circle);
        height: var(--circle);
        justify-content: center;
        border-radius: 50%;
        background: var(--hover-surface);
        flex-shrink: 0;
    }
    @media (prefers-reduced-motion: reduce) {
        .toggle :global(.chevron) { transition: none; }
    }
    @container (max-width: 900px) {
        .content { padding: 24px; }
        header { gap: 8px; }
        header .btn-secondary span { display: none; }
        header .btn-secondary { padding: 0 10px; }
    }
    @container (max-width: 680px) {
        .search { order: 1; flex-basis: 100%; max-width: none; }
    }
</style>
