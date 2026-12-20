import { onDestroy } from 'svelte';
import type { SSHConfig } from '../types';
import type { ElementEvent, RefObject } from '../utils/dom';
import type { ServerDrop } from '../utils/serverGroups';

// В сетке все строки одинаковой высоты. Граница между ячейками проходит
// посередине зазора, свободная часть последней строки ведёт в конец списка.
function locateDrop(container: HTMLElement, x: number, y: number): ServerDrop | null {
    const group = document.elementFromPoint(x, y)?.closest<HTMLElement>('[data-server-group]');
    if (!group || !container.contains(group)) return null;
    const groupId = group.dataset.serverGroup ?? '';
    const grid = group.querySelector<HTMLElement>('[data-server-grid]');
    const first = grid?.firstElementChild;
    const count = Number(group.dataset.count);
    if (!grid || !first) return { groupId, index: count, header: true };

    const bounds = grid.getBoundingClientRect();
    const cell = first.getBoundingClientRect();
    const style = getComputedStyle(grid);
    const gapX = parseFloat(style.columnGap);
    const gapY = parseFloat(style.rowGap);
    const columns = Math.max(1, Math.round((bounds.width + gapX) / (cell.width + gapX)));
    const column = Math.floor((x - bounds.left + gapX / 2) / (cell.width + gapX));
    const row = Math.floor((y - bounds.top + gapY / 2) / (cell.height + gapY));
    if (row < 0 && group.querySelector('[data-group-header]')) {
        return { groupId, index: count, header: true };
    }
    const index = Math.max(0, row) * columns + Math.max(0, Math.min(columns - 1, column));
    const full = count > 0 && count % columns === 0;
    return { groupId, index: Math.min(index, count), header: !!groupId && full && index >= count };
}

export function useServerReorder(onReorder: (source: SSHConfig, target: ServerDrop) => void) {
    const containerRef: RefObject<HTMLDivElement | null> = { current: null };
    let preview = $state.raw<{ source: SSHConfig; target: ServerDrop | null } | null>(null);
    let cancelDrag: (() => void) | null = null;
    let suppressClick = false;

    onDestroy(() => cancelDrag?.());

    const startDrag = (event: ElementEvent<PointerEvent, HTMLDivElement>, source: SSHConfig) => {
        if (event.button !== 0 || !event.isPrimary || event.pointerType === 'touch') return;
        if (event.target instanceof Element && event.target.closest('button, a, input')) return;
        cancelDrag?.();

        const card = event.currentTarget;
        const container = containerRef.current;
        if (!container) return;
        const { pointerId, clientX: startX, clientY: startY } = event;
        let x = startX;
        let y = startY;
        let ghost: HTMLElement | null = null;
        let frameId = 0;

        const updateTarget = () => {
            const target = locateDrop(container, x, y);
            if (!preview || preview.target?.groupId !== target?.groupId ||
                preview.target?.index !== target?.index || preview.target?.header !== target?.header) {
                preview = { source, target };
            }
        };

        const renderDrag = () => {
            if (!ghost) return;
            ghost.style.transform = `translate3d(${x - startX}px, ${y - startY}px, 0) scale(0.94)`;
            const bounds = container.getBoundingClientRect();
            const top = container.scrollTop;
            if (x >= bounds.left && x <= bounds.right && y >= bounds.top && y <= bounds.bottom) {
                const edge = Math.min(48, bounds.height / 4);
                if (y < bounds.top + edge) container.scrollTop -= Math.ceil((bounds.top + edge - y) / 4);
                else if (y > bounds.bottom - edge) container.scrollTop += Math.ceil((y - bounds.bottom + edge) / 4);
            }
            updateTarget();
            frameId = top !== container.scrollTop ? requestAnimationFrame(renderDrag) : 0;
        };

        const scheduleFrame = () => {
            if (ghost && !frameId) frameId = requestAnimationFrame(renderDrag);
        };

        const cleanup = () => {
            cancelAnimationFrame(frameId);
            window.removeEventListener('pointermove', handleMove);
            window.removeEventListener('pointerup', handleUp);
            window.removeEventListener('pointercancel', handleCancel);
            window.removeEventListener('keydown', handleKeyDown);
            window.removeEventListener('blur', cleanup);
            container.removeEventListener('scroll', scheduleFrame);
            container.removeEventListener('lostpointercapture', handleCancel);
            if (container.hasPointerCapture(pointerId)) container.releasePointerCapture(pointerId);
            ghost?.remove();
            container.classList.remove('server-reordering');
            preview = null;
            cancelDrag = null;
        };

        function handleMove(move: PointerEvent) {
            if (move.pointerId !== pointerId) return;
            if (!(move.buttons & 1)) return cleanup();
            x = move.clientX;
            y = move.clientY;
            if (!ghost) {
                if (Math.hypot(x - startX, y - startY) < 6) return;
                if (!card.isConnected || !container) return cleanup();
                // Карточка может сменить секцию или уступить место пунктиру.
                // Захват остаётся у постоянного контейнера до отпускания кнопки.
                container.setPointerCapture(pointerId);
                suppressClick = true;
                const rect = card.getBoundingClientRect();
                ghost = card.cloneNode(true) as HTMLElement;
                ghost.inert = true;
                ghost.classList.add('server-reorder-dragging');
                Object.assign(ghost.style, {
                    left: `${rect.left}px`, top: `${rect.top}px`,
                    width: `${rect.width}px`, height: `${rect.height}px`,
                });
                document.body.appendChild(ghost);
                container.classList.add('server-reordering');
            }
            move.preventDefault();
            scheduleFrame();
        }

        function handleUp(up: PointerEvent) {
            if (up.pointerId !== pointerId) return;
            if (ghost) {
                x = up.clientX;
                y = up.clientY;
                updateTarget();
            }
            const destination = preview?.target;
            cleanup();
            if (destination) onReorder(source, destination);
        }

        function handleCancel(cancel: PointerEvent) {
            if (cancel.pointerId === pointerId) cleanup();
        }

        function handleKeyDown(key: KeyboardEvent) {
            if (key.key === 'Escape') {
                key.preventDefault();
                cleanup();
            }
        }

        window.addEventListener('pointermove', handleMove, { passive: false });
        window.addEventListener('pointerup', handleUp);
        window.addEventListener('pointercancel', handleCancel);
        window.addEventListener('keydown', handleKeyDown);
        window.addEventListener('blur', cleanup);
        container.addEventListener('scroll', scheduleFrame);
        container.addEventListener('lostpointercapture', handleCancel);
        cancelDrag = cleanup;
    };

    return {
        containerRef,
        startDrag,
        get preview() { return preview; },
        resetClickSuppression() {
            if (!cancelDrag) suppressClick = false;
        },
        suppressDragClick(event: MouseEvent) {
            if (suppressClick && event.detail !== 0) {
                event.preventDefault();
                event.stopPropagation();
                suppressClick = false;
            }
        },
    };
}
