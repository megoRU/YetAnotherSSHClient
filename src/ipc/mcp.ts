import type { McpConfirmationRequest, McpLogItem, McpStatus } from '../types.js'

export type { McpConfirmationRequest, McpLogItem, McpStatus }

export interface OpenAiTunnelStatus {
    tunnelId: string;
    hasKey: boolean;
    enabled: boolean;
    autoStart: boolean;
    phase: 'disabled' | 'waiting' | 'connecting' | 'connected' | 'retrying' | 'failed';
    log: { event: string; httpStatus: number | null; timestamp: number; detail: string | null }[];
}

export interface OpenAiTunnelSettings {
    tunnelId: string;
    apiKey: string;
    enabled: boolean;
    autoStart: boolean;
    forgetKey: boolean;
}

export interface McpConfirmCommandPayload {
    id: string;
    approved: boolean;
}

export interface McpTerminalReadRequest {
    requestId: string;
    terminalId: string;
    mode: 'screen' | 'history';
    maxLines: number;
}

export interface McpTerminalSnapshot {
    text: string;
    cols: number;
    rows: number;
    truncated: boolean;
}
