export interface ModelWithStatus {
  status?: unknown;
}

interface ProviderCommands {
  initialize: string;
  hasAvailableModels: string;
  getAvailableModels: string;
}

const PROVIDER_COMMANDS: Record<string, ProviderCommands> = {
  tinyasr: {
    initialize: 'tinyasr_init',
    hasAvailableModels: 'tinyasr_has_available_models',
    getAvailableModels: 'tinyasr_get_available_models',
  },
  localWhisper: {
    initialize: 'whisper_init',
    hasAvailableModels: 'whisper_has_available_models',
    getAvailableModels: 'whisper_get_available_models',
  },
  parakeet: {
    initialize: 'parakeet_init',
    hasAvailableModels: 'parakeet_has_available_models',
    getAvailableModels: 'parakeet_get_available_models',
  },
};

/** Cloud providers have no local model; they are ready once an API key is saved. */
const CLOUD_PROVIDERS = new Set(['groq']);

const LOCAL_PROVIDERS = new Set(Object.keys(PROVIDER_COMMANDS));

export function isLocalProvider(provider: string): boolean {
  return LOCAL_PROVIDERS.has(provider);
}

export function isCloudProvider(provider: string): boolean {
  return CLOUD_PROVIDERS.has(provider);
}

export function getProviderCommands(provider: string): ProviderCommands | null {
  return PROVIDER_COMMANDS[provider] ?? null;
}

export function hasDownloadingModel(models: ModelWithStatus[]): boolean {
  return models.some(({ status }) => (
    status === 'Downloading'
    || (status !== null && typeof status === 'object' && 'Downloading' in status)
  ));
}
