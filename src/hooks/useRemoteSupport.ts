import { invoke } from '@tauri-apps/api/core';

export interface RemoteSupportState {
  running: boolean;
  url?: string;
  user?: string;
  secondsLeft?: number;
  qrSvg?: string;
  sshCommand?: string;
}

export const getRemoteSupportStatus = () => invoke<RemoteSupportState>('remote_support_status');
export const startRemoteSupport = () => invoke<RemoteSupportState>('start_remote_support');
export const stopRemoteSupport = () => invoke<void>('stop_remote_support');
