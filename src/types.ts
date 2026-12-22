import type { Language } from './utils/translations';

export interface SSHConfig {
    id?: string;
    categoryId?: string;
    name: string;
    user: string;
    host: string;
    port: number;
    password?: string;
    /**
     * Парольная фраза зашифрованного приватного ключа. Передаётся в подключении и
     * в конфиг не пишется: в вольте хранится как encryptedKeyPassphrases[id].
     */
    keyPassphrase?: string;
    authType?: 'password' | 'key';
    privateKey?: EncryptedSecret;
    privateKeyPath?: string;
    osPrettyName?: string;
    initialCommands?: string;
    sftpDefaultDirectory?: string;
    monitoring?: boolean;
    /**
     * Отпечаток ключа хоста в формате OpenSSH (`SHA256:…`).
     *
     * Принадлежит main-процессу: он пишет его при подтверждении и удаляет по
     * явной команде. В снимке конфига из рендерера поле не хранится как
     * источник истины — `saveConfig` восстанавливает его из main.
     */
    fingerprint?: string;
}

/** Служебные метки автообновления внутри конфига. */
export interface UpdaterState {
    lastCheck?: number;
    lastDownload?: number;
    lastInstall?: number;
    skippedVersion?: string;
    notifiedVersion?: string;
}

export interface EncryptionInfo {
    version: number;
    salt: string;
    check?: EncryptedSecret;
}

export interface EncryptedSecret {
    iv: string;
    tag: string;
    data: string;
}

export interface ServerCategory {
    id: string;
    name: string;
    collapsed: boolean;
}

export interface AppConfig {
    cachedRecoveryKey?: string;
    hasAcknowledgedRecoveryKey?: boolean;
    /**
     * Секреты продублированы в системное хранилище.
     *
     * `true` — в системном хранилище лежит каждый секрет, поэтому мастер-ключ не
     * нужен ни на старте, ни при подключении. `false` — часть секретов осталась
     * только в вольте. `undefined` — перенос ещё не выполнялся.
     */
    secretsInSystemStore?: boolean;
    terminalTheme: string;
    terminalFontName: string;
    terminalFontSize: number;
    uiFontName: string;
    uiFontSize: number; // Базовый размер шрифта UI (px), по умолчанию 14px
    theme: string;
    language: Language;
    x: number;
    y: number;
    width: number;
    height: number;
    maximized: boolean;
    lastUpdateCheck?: number;
    enableTerminalContextMenu: boolean;
    terminalScrollSensitivity: number;
    terminalScrollback: number;
    keywordHighlighting: boolean;
    sftpSoundEnabled: boolean;
    sftpSoundVolume: number;
    sftpFlashIcon: boolean;
    sftpDeletePartialOnCancel?: boolean;
    activeTabColorEnabled: boolean;
    alwaysShowHoverOnInactiveTabs: boolean;
    serverCardSize: 'standard' | 'compact' | 'medium';
    isOnboardingCompleted: boolean;
    sidebarEnabled: boolean;
    sidebarPosition: 'left' | 'right';
    fileAssociations: Record<string, string>;
    mcpEnabled: boolean;
    mcpPort: number;
    /**
     * Адрес прослушивания MCP-сервера: `'127.0.0.1'` — только этот ПК,
     * `'0.0.0.0'` — все IPv4-интерфейсы. Поле необязательное, потому что в
     * конфигах, записанных до появления настройки, его нет.
     */
    mcpListenAddress?: McpListenAddress;
    mcpToken: string;
    /**
     * Режим обработки опасных команд MCP:
     * `'ask'` — запросить подтверждение перед опасной командой,
     * `'allow'` — выполнять без вопросов.
     */
    mcpDangerousCommandMode: McpDangerMode;
    /**
     * Правила опасных команд, отключённые пользователем
     * (не считаются опасными). Пусто ⇒ опасны все.
     */
    mcpDisabledDangerCommands: string[];
    mcpAllowedServerIds: string[];
    clientId: string;
    /** Служебные метки автообновления (время проверки, пропущенные версии). */
    updater?: UpdaterState;
    encryption?: EncryptionInfo;
    encryptedPasswords?: Record<string, EncryptedSecret>;
    /** Парольные фразы зашифрованных ключей по id сервера. */
    encryptedKeyPassphrases?: Record<string, EncryptedSecret>;
    /**
     * Отправка анонимного отчёта об установке (телеметрия, см.
     * `src-tauri/src/telemetry.rs`). Необязательное поле: в конфигах без него
     * телеметрия считается включённой — она была включена всегда, и
     * обновление не должно выключать её молча.
     */
    telemetryEnabled?: boolean;
    serverCategories?: ServerCategory[];
    uncategorizedCollapsed?: boolean;
    favorites: SSHConfig[];
}

export interface SftpFileEntry {
    filename: string;
    longname: string;
    attrs: {
        mode: number;
        uid: number;
        gid: number;
        size: number;
        atime: number;
        mtime: number;
    };
    targetAttrs?: SftpFileEntry['attrs'];
}

export interface SftpProgress {
    id: string;
    remotePath: string;
    progress: number;
    transferred?: number;
    total?: number;
    type: 'upload' | 'download';
}

export interface SftpConnectPayload {
    id: string;
    config: SSHConfig;
}

export interface SftpDownloadResult {
    remotePath: string;
    localPath?: string;
    isDir?: boolean;
    size?: number;
}

export interface SftpUploadResult {
    remotePath: string;
    isDir?: boolean;
    items?: SftpUploadResult[];
    cancelled?: boolean;
    size?: number;
}

export type SftpTransferStatus = 'active' | 'success' | 'error' | 'cancelled';

export interface Transfer {
    id: string;
    groupId?: string;
    filename: string;
    remotePath: string;
    progress: number;
    size?: number;
    type: 'upload' | 'download';
    status: SftpTransferStatus;
    error?: string;
    isDir?: boolean;
}

export interface PendingFileUpdate {
    localPath: string;
    remotePath: string;
    filename: string;
    selected: boolean;
    isDir?: boolean;
}

/** Кандидат на загрузку (файл или папка) с заранее сгенерированным transferId. */
export interface UploadCandidate {
    localPath: string;
    filename: string;
    remotePath: string;
    transferId: string;
    size: number;
    isDir?: boolean;
}

/** Опции выполнения загрузки, сохраняющие поведение конкретного источника (кнопка / drag&drop). */
export interface StartUploadOptions {
    pendingDeletesOnError?: boolean;
    showErrorModal?: boolean;
}

/** Контекст загрузки, ожидающей подтверждения перезаписи (окно overwriteConfirm). */
export interface PendingUploadContext {
    items: UploadCandidate[];
    options: StartUploadOptions;
    remoteDir: string;
}

/** Структурированные статусы SFTP-соединения (без привязки к локали). */
export type SftpStatusKind = 'ready' | 'connection-ended' | 'connection-closed';

/** Структурированные коды ошибок SFTP-соединения (без привязки к локали). */
export type SftpErrorKind = 'auth-failure' | 'tcp-timeout' | 'socket-error' | 'ssh-error' | 'config-error';

/** Событие статуса SFTP-соединения от main-процесса. */
export interface SftpStatusEvent {
    kind: SftpStatusKind;
    message?: string;
}

/** Событие ошибки SFTP-соединения от main-процесса. */
export interface SftpErrorEvent {
    kind: SftpErrorKind;
    message?: string;
}

/** Структурированные статусы SSH-соединения, не зависящие от языка интерфейса. */
export type SshStatusKind = 'connected' | 'closed' | 'login-required' | 'auth-cancelled';

export interface SshStatusEvent {
    kind: SshStatusKind;
    message?: string;
}

export type SshErrorKind = 'auth-failure' | 'ssh-error';

export interface SshErrorEvent {
    kind: SshErrorKind;
    message: string;
}

export interface UpdateInfo {
    version: string;
    url?: string;
    releaseNotes?: string;
}

export interface UpdateProgress {
    percent: number;
    total: number;
    transferred: number;
}

export interface SshConnectPayload {
    id: string;
    config: SSHConfig;
    cols?: number;
    rows?: number;
}

export interface LocalTerminalStartPayload {
    id: string;
    cols?: number;
    rows?: number;
}

/** Результат handshake создания локального PTY (ipcMain.handle / ipcRenderer.invoke) */
export type LocalTerminalStartResult =
    | { ok: true; pid: number }
    | { ok: false; error: string };

export type UpdateStatus = 'idle' | 'checking' | 'available' | 'not-available' | 'downloading' | 'downloaded' | 'installing' | 'error';

export interface Tab {
    id: string;
    type: 'home' | 'ssh' | 'settings' | 'connection' | 'sftp' | 'mcp' | 'local-terminal';
    subType?: string;
    monitoring?: boolean;
    title: string;
    config?: SSHConfig;
}

export type NotificationType = 'success' | 'error' | 'info' | 'warning';


export interface NotificationAction {
    label: string;
    onClick: () => void | Promise<void>;
    cancelLabel?: string;
}

export type McpServerState = 'disabled' | 'starting' | 'running' | 'stopping' | 'failed';

/**
 * Адрес прослушивания MCP-сервера. Набор закрытый — тот же, что в
 * `config.rs`: `DEFAULT_MCP_LISTEN_ADDRESS` / `MCP_LISTEN_ADDRESS_ALL`.
 * В `McpStatus` его нет намеренно: адрес — это настройка, её значение живёт в
 * конфиге, а сервер всегда слушает ровно то, что там записано.
 */
export type McpListenAddress = '127.0.0.1' | '0.0.0.0';

export interface McpConfirmationRequest {
    id: string;
    connectionId: string;
    serverName: string;
    command: string;
    sessionId?: string;
}

export interface McpAgent {
    id: string;
    name: string;
    version?: string;
    lastSeen: number;
}

/** Режим обработки опасных команд MCP. */
export type McpDangerMode = 'ask' | 'allow';

/** Категория опасных команд из каталога бэкенда. */
export interface McpDangerCategory {
    /** Стабильный идентификатор — ключ локализации `mcp.dangerCategory.<id>`. */
    id: string;
    /** Строки правил: одиночное слово (`rm`) или фраза (`systemctl restart ssh`). */
    commands: string[];
}

export interface McpStatus {
    enabled: boolean;
    running: boolean;
    state?: McpServerState;
    port: number;
    executable?: string | null;
    connectedAgents: number;
    agents?: McpAgent[];
    /** Режим обработки опасных команд: `ask` | `allow`. */
    dangerMode?: McpDangerMode;
    /** Каталог опасных категорий с командами. */
    dangerCommands?: McpDangerCategory[];
    /** Правила, отключённые пользователем. */
    disabledDangerCommands?: string[];
    allowedServerIds: string[];
    pendingConfirmations?: McpConfirmationRequest[];
    error?: string;
}

export type McpLogStatus = 'pending' | 'approved' | 'rejected' | 'running' | 'success' | 'failed' | 'cancelled';

/**
 * Базовые поля, присутствующие в любом событии MCP-таймлайна.
 * Дискриминант `kind` определяет, какие поля доступны дальше.
 */
export interface McpLogItemBase {
    id: string;
    timestamp: number;
    connectionId: string;
    action: string;
    runId?: string;
    status: McpLogStatus;
}

/** Начало агентского запуска (run). */
export interface McpRunStartLog extends McpLogItemBase {
    kind: 'start';
    toolName?: string;
    startedAt: number;
}

/** Вызов инструмента: ожидание подтверждения или выполнение. */
export interface McpToolCallLog extends McpLogItemBase {
    kind: 'tool_call';
    toolName?: string;
    command?: string;
    args?: unknown;
    startedAt?: number;
    error?: string;
}

/** Итоговый результат выполнения инструмента. */
export interface McpToolResultLog extends McpLogItemBase {
    kind: 'tool_result';
    toolName?: string;
    command?: string;
    startedAt?: number;
    durationMs?: number;
    stdout?: string;
    stderr?: string;
    exitCode?: number | null;
    error?: string;
}

/** Завершение агентского запуска (run). */
export interface McpRunEndLog extends McpLogItemBase {
    kind: 'end';
    startedAt: number;
    durationMs: number;
}

export type McpLogItem = McpRunStartLog | McpToolCallLog | McpToolResultLog | McpRunEndLog;

export const VERSION = '5.0.0';
