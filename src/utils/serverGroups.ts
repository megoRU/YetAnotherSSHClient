import type { AppConfig, ServerCategory, SSHConfig } from '../types';

export interface ServerGroup extends ServerCategory {
    servers: SSHConfig[];
}

export interface ServerDrop {
    groupId: string;
    index: number;
    header: boolean;
}

export function groupServers(config: AppConfig, query: string, defaultName: string): ServerGroup[] {
    const groups = new Map<string, ServerGroup>();
    for (const category of config.serverCategories ?? []) {
        groups.set(category.id, { ...category, servers: [] });
    }
    const fallback: ServerGroup = {
        id: '',
        name: defaultName,
        collapsed: groups.size > 0 && !!config.uncategorizedCollapsed,
        servers: [],
    };
    groups.set('', fallback);
    for (const server of config.favorites) {
        const group = groups.get(server.categoryId ?? '') ?? fallback;
        if (!query || [server.name, server.host, server.user, group.id && group.name].some(
            (value) => value?.toLowerCase().includes(query),
        )) {
            group.servers.push(server);
        }
    }
    return [...groups.values()].filter((group) => !query || group.servers.length);
}

export function sameServer(a: SSHConfig, b: SSHConfig) {
    return a.id ? a.id === b.id : a === b;
}

export function moveServer(config: AppConfig, source: SSHConfig, group: ServerGroup, index: number): AppConfig {
    const favorites = [...config.favorites];
    const from = favorites.findIndex((server) => sameServer(server, source));
    if (from < 0) return config;
    const current = group.servers.findIndex((server) => sameServer(server, source));
    if (current >= 0) {
        if (current === Math.min(index, group.servers.length - 1)) return config;
        // При фильтрации меняются только позиции видимых карточек в этой группе.
        const ordered = [...group.servers];
        const [moved] = ordered.splice(current, 1);
        ordered.splice(index, 0, moved);
        const visible = new Set(group.servers);
        let cursor = 0;
        return { ...config, favorites: favorites.map((server) => visible.has(server) ? ordered[cursor++] : server) };
    }

    const [moved] = favorites.splice(from, 1);
    const anchor = group.servers[index] ?? group.servers.at(-1);
    const position = anchor ? favorites.indexOf(anchor) + Number(index >= group.servers.length) : favorites.length;
    favorites.splice(position, 0, { ...moved, categoryId: group.id || undefined });
    return { ...config, favorites };
}
