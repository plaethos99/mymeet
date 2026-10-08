import { invoke } from '@tauri-apps/api/core';
import { Store, type StoreOptions } from '@tauri-apps/plugin-store';

/**
 * Settings stores that follow the app's data folder: in the portable build
 * they live in `<app folder>\data`, otherwise in the usual app data folder.
 * Always open stores through this instead of `Store.load('name.json')`.
 */
const paths = new Map<string, Promise<string>>();

export function storePath(name: string): Promise<string> {
  let path = paths.get(name);
  if (!path) {
    path = invoke<string>('get_store_path', { name });
    paths.set(name, path);
  }
  return path;
}

export async function loadStore(name: string, options?: StoreOptions): Promise<Store> {
  return Store.load(await storePath(name), options);
}

/** The folder the app keeps its data in. */
export function appDataFolder(): Promise<string> {
  return invoke<string>('get_app_data_dir');
}
