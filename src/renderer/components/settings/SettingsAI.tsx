import { t } from '../../lib/i18n';
import { useCallback, useEffect, useState } from 'react';

import { AnimatePresence, motion } from 'framer-motion';
import { PILL_SLIDE, fadeVariants, heightVariants } from '../../lib/animation';
import { cn } from '../../lib/utils';
import { getUntask } from '../../lib/untask';
import { selectAiEnabled, useAppStore } from '../../stores/appStore';
import { ApiKeyManager, type OllamaConnectionStatus } from './ApiKeyManager';
import type { OllamaPullProgressPayload } from '../../../types/ipc';
import { BonsaiInstaller } from './BonsaiInstaller';
import { CompatibleServer } from './CompatibleServer';
import { BonsaiGeneration } from './BonsaiGeneration';
import { BONSAI_9B, ModelCatalogView, getCuratedModelsForProvider, type OllamaModelOption } from './ModelCatalogView';
import { ProviderSelector, type ProviderType } from './ProviderSelector';
import { SegmentedControl } from './SegmentedControl';
import { SettingsMemoryTab } from './SettingsMemoryTab';
import { SettingsRow } from './SettingsRow';
import { SettingsSection } from './SettingsSection';

// ─── Provider types ──────────────────────────────────────────────────────────

const PROVIDER_LABELS: Record<ProviderType, string> = {
  openrouter: 'OpenRouter',
  openai: 'OpenAI',
  compatible: 'your configured OpenAI-compatible server',
  anthropic: 'Anthropic',
  ollama: 'Ollama',
  bonsai: 'Bonsai',
  inception: 'Inception Labs',
};

// ─── Setting key constants ────────────────────────────────────────────────────

const SETTING_KEY_AI_PROVIDER = 'ai_provider';
const SETTING_KEY_AI_OLLAMA_BASE_URL = 'ai_ollama_base_url';

const DEFAULT_OLLAMA_BASE_URL = 'http://localhost:11434';

// ─── Helpers ──────────────────────────────────────────────────────────────────

const isValidProvider = (value: string): value is ProviderType =>
  Object.hasOwn(PROVIDER_LABELS, value);

// A remote Ollama host may serve other clients. Reload only an endpoint on this Mac.
function isLoopback(baseUrl: string) {
  try {
    const { protocol, hostname } = new URL(baseUrl);
    const host = hostname.replace(/\.$/, '');
    return ['http:', 'https:'].includes(protocol)
      && (host === 'localhost' || host === '[::1]' || /^127\.\d+\.\d+\.\d+$/.test(host));
  } catch {
    return false;
  }
}

const SETTING_KEY_AI_INCEPTION_DIFFUSION_MODE = 'ai_inception_diffusion_mode';

// ─── Hook: AI tab state ──────────────────────────────────────────────────────

const useAITabState = (
  setError: (error: string | null) => void,
  setNotice: (notice: string | null) => void,
) => {
  const aiEnabled = useAppStore(selectAiEnabled);
  const setAiEnabledStore = useAppStore((state) => state.setAiEnabled);

  // AI enabled
  const [isLoadingAiEnabled, setIsLoadingAiEnabled] = useState(false);

  // Provider
  const [provider, setProvider] = useState<ProviderType>('openrouter');
  const [isLoadingProvider, setIsLoadingProvider] = useState(false);

  // API key state (for keyed providers)
  const [apiKeyInput, setApiKeyInput] = useState('');
  const [hasApiKey, setHasApiKey] = useState(false);
  const [isLoadingApiKey, setIsLoadingApiKey] = useState(false);
  const [isSavingApiKey, setIsSavingApiKey] = useState(false);
  const [apiKeyValid, setApiKeyValid] = useState<boolean | null>(null);
  const [apiKeyValidating, setApiKeyValidating] = useState(false);
  const [apiKeyError, setApiKeyError] = useState<string | null>(null);

  // Ollama base URL
  const [ollamaBaseUrl, setOllamaBaseUrl] = useState(DEFAULT_OLLAMA_BASE_URL);
  const [isLoadingOllamaUrl, setIsLoadingOllamaUrl] = useState(false);
  const [isSavingOllamaUrl, setIsSavingOllamaUrl] = useState(false);

  // Ollama detection
  const [ollamaStatus, setOllamaStatus] = useState<OllamaConnectionStatus>('loading');
  const [ollamaModels, setOllamaModels] = useState<OllamaModelOption[]>([]);
  const [detectedBaseUrl, setDetectedBaseUrl] = useState<string>(DEFAULT_OLLAMA_BASE_URL);

  // Ollama pull
  const [pullProgress, setPullProgress] = useState<OllamaPullProgressPayload | null>(null);

  // Inception diffusion mode
  const [inceptionMode, setInceptionMode] = useState<'streaming' | 'diffusion'>('streaming');
  const [isLoadingInceptionMode, setIsLoadingInceptionMode] = useState(false);

  // Model
  const [selectedModelId, setSelectedModelId] = useState<string | null>(null);
  const [isLoadingModel, setIsLoadingModel] = useState(false);

  // Behavior
  const [autonomyMode, setAutonomyMode] = useState<'auto' | 'confirm'>('auto');
  const [isLoadingAutonomy, setIsLoadingAutonomy] = useState(false);
  const [retentionMode, setRetentionMode] = useState<'session' | '30d' | 'forever'>('session');
  const [isLoadingRetention, setIsLoadingRetention] = useState(false);

  // Sub-tabs
  const [activeSubTab, setActiveSubTab] = useState<'ai' | 'identity' | 'knowledge'>('ai');

  // ─── Loaders ──────────────────────────────────────────────────────────────

  const loadAiEnabled = useCallback(async () => {
    try {
      setIsLoadingAiEnabled(true);
      const result = await getUntask().settings.getAiEnabled();
      setAiEnabledStore(result.enabled);
    } catch (e) {
      setError(e instanceof Error ? e.message : t('Failed to load AI enabled setting.'));
    } finally {
      setIsLoadingAiEnabled(false);
    }
  }, [setError, setAiEnabledStore]);

  const loadProvider = useCallback(async () => {
    try {
      setIsLoadingProvider(true);
      const stored = await getUntask().settings.get(SETTING_KEY_AI_PROVIDER);
      const resolved = stored && isValidProvider(stored) ? stored : 'openrouter';
      setProvider(resolved);
      return resolved;
    } catch (e) {
      setError(e instanceof Error ? e.message : t('Failed to load AI provider.'));
      return 'openrouter' as ProviderType;
    } finally {
      setIsLoadingProvider(false);
    }
  }, [setError]);

  const loadApiKeyStatus = useCallback(async (prov: ProviderType) => {
    if (prov === 'ollama' || prov === 'bonsai' || prov === 'compatible') { return; }
    try {
      setIsLoadingApiKey(true);
      setApiKeyValid(null);
      setApiKeyError(null);
      const result = await getUntask().apiKeys.has(prov);
      setHasApiKey(result.hasKey);
      setApiKeyInput('');
    } catch (e) {
      setError(e instanceof Error ? e.message : t('Failed to check API key status.'));
    } finally {
      setIsLoadingApiKey(false);
    }
  }, [setError]);

  const loadOllamaBaseUrl = useCallback(async () => {
    try {
      setIsLoadingOllamaUrl(true);
      const stored = await getUntask().settings.get(SETTING_KEY_AI_OLLAMA_BASE_URL);
      setOllamaBaseUrl(stored && stored.trim().length > 0 ? stored.trim() : DEFAULT_OLLAMA_BASE_URL);
    } catch (e) {
      setError(e instanceof Error ? e.message : t('Failed to load Ollama base URL.'));
    } finally {
      setIsLoadingOllamaUrl(false);
    }
  }, [setError]);

  const loadOllamaStatus = useCallback(async () => {
    try {
      setOllamaStatus('loading');
      const result = await getUntask().chat.getOllamaStatus();
      setOllamaStatus(result.status);
      setDetectedBaseUrl(result.baseUrl);
      setOllamaBaseUrl(result.baseUrl);
      setOllamaModels(
        result.models.map((m) => ({
          name: m.name,
          parameterSize: m.parameterSize,
          supportsTools: m.supportsTools,
        })),
      );
      return result;
    } catch {
      setOllamaStatus('not_running');
      return null;
    }
  }, []);

  const loadSelectedModel = useCallback(async () => {
    try {
      setIsLoadingModel(true);
      const result = await getUntask().chat.getSelectedModel();
      setSelectedModelId(result.modelId);
    } catch (e) {
      setError(e instanceof Error ? e.message : t('Failed to load selected model.'));
    } finally {
      setIsLoadingModel(false);
    }
  }, [setError]);

  const loadAutonomyMode = useCallback(async () => {
    try {
      setIsLoadingAutonomy(true);
      const result = await getUntask().chat.getAutonomyMode();
      setAutonomyMode(result.mode);
    } catch (e) {
      setError(e instanceof Error ? e.message : t('Failed to load autonomy mode.'));
    } finally {
      setIsLoadingAutonomy(false);
    }
  }, [setError]);

  const loadRetentionMode = useCallback(async () => {
    try {
      setIsLoadingRetention(true);
      const result = await getUntask().chat.getRetentionMode();
      setRetentionMode(result.mode);
    } catch (e) {
      setError(e instanceof Error ? e.message : t('Failed to load retention mode.'));
    } finally {
      setIsLoadingRetention(false);
    }
  }, [setError]);

  const loadInceptionMode = useCallback(async () => {
    try {
      setIsLoadingInceptionMode(true);
      const stored = await getUntask().settings.get(SETTING_KEY_AI_INCEPTION_DIFFUSION_MODE);
      const resolved = stored === 'diffusion' ? 'diffusion' : 'streaming';
      setInceptionMode(resolved);
    } catch (e) {
      setError(e instanceof Error ? e.message : t('Failed to load inception mode.'));
    } finally {
      setIsLoadingInceptionMode(false);
    }
  }, [setError]);

  useEffect(() => {
    void (async () => {
      await loadAiEnabled();
      const resolvedProvider = await loadProvider();
      void loadApiKeyStatus(resolvedProvider);
      void loadOllamaBaseUrl();
      void loadSelectedModel();
      void loadAutonomyMode();
      void loadRetentionMode();

      if (resolvedProvider === 'ollama') {
        void loadOllamaStatus();
      }
      if (resolvedProvider === 'inception') {
        void loadInceptionMode();
      }
    })();
  }, [
    loadAiEnabled,
    loadProvider,
    loadApiKeyStatus,
    loadOllamaBaseUrl,
    loadOllamaStatus,
    loadSelectedModel,
    loadAutonomyMode,
    loadRetentionMode,
    loadInceptionMode,
  ]);

  // ─── Ollama pull progress listener ────────────────────────────────────────

  useEffect(() => {
    const unsub = getUntask().chat.onOllamaPullProgress((progress) => {
      setPullProgress(progress);
      if (progress.status === 'success') {
        void loadOllamaStatus();
        setTimeout(() => setPullProgress(null), 2000);
      } else if (progress.status === 'error') {
        setTimeout(() => setPullProgress(null), 5000);
      }
    });
    return unsub;
  }, [loadOllamaStatus]);

  // ─── Handlers ─────────────────────────────────────────────────────────────

  const handleAiEnabledChange = useCallback(
    async (value: 'on' | 'off') => {
      const enabled = value === 'on';
      if (enabled === aiEnabled) { return; }
      setIsLoadingAiEnabled(true);
      setAiEnabledStore(enabled);
      setNotice(null);
      setError(null);

      try {
        await getUntask().settings.setAiEnabled(enabled);
        setNotice(enabled ? t('AI assistant enabled.') : t('AI assistant disabled. App works as pure task manager.'));
      } catch (e) {
        await loadAiEnabled();
        setError(String(e));
      } finally {
        setIsLoadingAiEnabled(false);
      }
    },
    [aiEnabled, setError, setNotice, setAiEnabledStore, loadAiEnabled],
  );

  const handleProviderChange = useCallback(
    async (value: string) => {
      if (!isValidProvider(value) || value === provider) { return; }
      setIsLoadingProvider(true);
      setSelectedModelId(null);
      setProvider(value);
      setApiKeyInput('');
      setApiKeyValid(null);
      setApiKeyError(null);
      setNotice(null);
      setError(null);

      try {
        await getUntask().settings.set(SETTING_KEY_AI_PROVIDER, value);

        if (value === 'bonsai' || value === 'compatible') {
          // Both providers resolve their effective model in the backend.
          await loadSelectedModel();
        } else if (value === 'ollama') {
          // Ask Ollama which model exists before requesting a load.
          const detection = await loadOllamaStatus();
          if (detection?.defaultModelName) {
            const stored = await getUntask().chat.getSelectedModel();
            const modelId = detection.models.some(model => model.name === stored.modelId)
              ? stored.modelId : detection.defaultModelName;
            const result = await getUntask().chat.setSelectedModel({ modelId });
            setSelectedModelId(result.modelId);
          }
        } else {
          // Load key status for new provider
          await loadApiKeyStatus(value);

          if (value === 'inception') {
            void loadInceptionMode();
          }

          // Reset selected model to provider default
          const providerModels = getCuratedModelsForProvider(value);
          const defaultModel = providerModels.find((m) => m.isDefault) ?? providerModels[0];
          if (defaultModel) {
            const result = await getUntask().chat.setSelectedModel({ modelId: defaultModel.id });
            setSelectedModelId(result.modelId);
          }
        }

        setNotice(t('Provider changed to {provider}.', { provider: t(PROVIDER_LABELS[value]) }));
      } catch (e) {
        // A provider change can be persisted even when loading its model fails.
        await loadProvider();
        await loadSelectedModel();
        setError(String(e));
      } finally {
        setIsLoadingProvider(false);
      }
    },
    [provider, setError, setNotice, loadApiKeyStatus, loadOllamaStatus, loadInceptionMode, loadProvider, loadSelectedModel],
  );

  const handleSaveApiKey = useCallback(async () => {
    const normalized = apiKeyInput.trim();
    if (normalized.length === 0) {
      setError(t('Enter a {provider} API key before saving.', { provider: t(PROVIDER_LABELS[provider]) }));
      return;
    }

    try {
      setIsSavingApiKey(true);
      setError(null);
      setNotice(null);
      setApiKeyError(null);
      await getUntask().apiKeys.set(provider, normalized);
      setHasApiKey(true);
      setApiKeyInput('');
      setApiKeyValid(null);
      setNotice(t('{provider} API key saved.', { provider: t(PROVIDER_LABELS[provider]) }));
    } catch (e) {
      setError(e instanceof Error ? e.message : t('Failed to save API key.'));
    } finally {
      setIsSavingApiKey(false);
    }
  }, [apiKeyInput, provider, setError, setNotice]);

  const handleValidateApiKey = useCallback(async () => {
    const normalized = apiKeyInput.trim();
    if (normalized.length === 0) {
      setError(t('Enter a {provider} API key to validate.', { provider: t(PROVIDER_LABELS[provider]) }));
      return;
    }

    try {
      setApiKeyValidating(true);
      setApiKeyValid(null);
      setApiKeyError(null);
      setError(null);
      setNotice(null);
      const result = await getUntask().apiKeys.validate(provider, normalized);
      setApiKeyValid(result.valid);
      if (!result.valid) {
        setApiKeyError(result.error ?? t('Key validation failed.'));
      } else {
        setNotice(t('API key is valid.'));
      }
    } catch (e) {
      setApiKeyValid(false);
      setApiKeyError(e instanceof Error ? e.message : t('Validation failed.'));
    } finally {
      setApiKeyValidating(false);
    }
  }, [apiKeyInput, provider, setError, setNotice]);

  const handleClearApiKey = useCallback(async () => {
    try {
      setIsSavingApiKey(true);
      setError(null);
      setNotice(null);
      setApiKeyError(null);
      await getUntask().apiKeys.delete(provider);
      setHasApiKey(false);
      setApiKeyInput('');
      setApiKeyValid(null);
      setNotice(t('{provider} API key cleared.', { provider: t(PROVIDER_LABELS[provider]) }));
    } catch (e) {
      setError(e instanceof Error ? e.message : t('Failed to clear API key.'));
    } finally {
      setIsSavingApiKey(false);
    }
  }, [provider, setError, setNotice]);

  const handleSaveOllamaUrl = useCallback(async (): Promise<boolean> => {
    const normalized = ollamaBaseUrl.trim();
    if (normalized.length === 0) {
      setError(t('Enter a valid Ollama base URL.'));
      return false;
    }

    try {
      setIsSavingOllamaUrl(true);
      setError(null);
      setNotice(null);
      await getUntask().settings.set(SETTING_KEY_AI_OLLAMA_BASE_URL, normalized);
      setNotice(t('Ollama base URL saved.'));
      await loadOllamaStatus();
      return true;
    } catch (e) {
      // The endpoint may have been saved before its selected model failed to load.
      await loadOllamaBaseUrl();
      await loadOllamaStatus();
      setError(String(e));
      return false;
    } finally {
      setIsSavingOllamaUrl(false);
    }
  }, [ollamaBaseUrl, setError, setNotice, loadOllamaBaseUrl, loadOllamaStatus]);

  const handleModelChange = useCallback(
    async (modelId: string) => {
      if (modelId === selectedModelId) { return; }
      setIsLoadingModel(true);
      setSelectedModelId(modelId);
      setNotice(null);
      setError(null);

      try {
        const result = await getUntask().chat.setSelectedModel({ modelId });
        setSelectedModelId(result.modelId);
        setNotice(t('Model updated.'));
      } catch (e) {
        await loadSelectedModel();
        setError(String(e));
      } finally {
        setIsLoadingModel(false);
      }
    },
    [selectedModelId, setError, setNotice, loadSelectedModel],
  );

  const reloadModel = useCallback(async () => {
    setIsLoadingModel(true);
    setError(null);
    setNotice(null);
    try {
      await getUntask().chat.reloadLocalModel();
      setNotice(t('Model reloaded.'));
    } catch (error) {
      setError(String(error));
    } finally {
      setIsLoadingModel(false);
    }
  }, [setError, setNotice]);

  const handleAutonomyChange = useCallback(
    async (mode: 'auto' | 'confirm') => {
      const previousMode = autonomyMode;
      setAutonomyMode(mode);
      setNotice(null);
      setError(null);

      try {
        const result = await getUntask().chat.setAutonomyMode({ mode });
        setAutonomyMode(result.mode);
        setNotice(t('Autonomy mode set to {mode}.', { mode: t(result.mode) }));
      } catch (e) {
        setAutonomyMode(previousMode);
        setError(e instanceof Error ? e.message : t('Failed to update autonomy mode.'));
      }
    },
    [autonomyMode, setError, setNotice],
  );

  const handleRetentionChange = useCallback(
    async (mode: 'session' | '30d' | 'forever') => {
      const previousMode = retentionMode;
      setRetentionMode(mode);
      setNotice(null);
      setError(null);

      try {
        const result = await getUntask().chat.setRetentionMode({ mode });
        setRetentionMode(result.mode);
        setNotice(t('Chat retention set to {mode}.', { mode: mode === '30d' ? t('30 days') : t(mode) }));
      } catch (e) {
        setRetentionMode(previousMode);
        setError(e instanceof Error ? e.message : t('Failed to update retention mode.'));
      }
    },
    [retentionMode, setError, setNotice],
  );

  const handleInceptionModeChange = useCallback(
    async (mode: 'streaming' | 'diffusion') => {
      const previousMode = inceptionMode;
      setInceptionMode(mode);
      setNotice(null);
      setError(null);

      try {
        await getUntask().settings.set(SETTING_KEY_AI_INCEPTION_DIFFUSION_MODE, mode);
        setNotice(t('Output mode set to {mode}.', { mode: t(mode) }));
      } catch (e) {
        setInceptionMode(previousMode);
        setError(e instanceof Error ? e.message : t('Failed to update output mode.'));
      }
    },
    [inceptionMode, setError, setNotice],
  );

  const handleApiKeyInputChange = useCallback((value: string) => {
    setApiKeyInput(value);
    setApiKeyValid(null);
    setApiKeyError(null);
  }, []);

  const handlePullModel = useCallback(
    async (model: string) => {
      setError(null);
      setNotice(null);
      try {
        const result = await getUntask().chat.pullOllamaModel({ model });
        if (result.ok) {
          // Auto-select the newly pulled model after list refresh
          const status = await getUntask().chat.getOllamaStatus();
          const matchedModel = status.models.find(
            (m) => m.name === model || m.name === `${model}:latest` || m.name.startsWith(`${model}:`),
          );
          if (matchedModel) {
            await handleModelChange(matchedModel.name);
          }
        } else if (result.error) {
          setError(result.error);
        }
      } catch (e) {
        setError(e instanceof Error ? e.message : t('Failed to pull model.'));
      }
    },
    [handleModelChange, setError, setNotice],
  );

  const handleCancelPull = useCallback(() => {
    void getUntask().chat.cancelOllamaPull();
    setPullProgress(null);
  }, []);

  return {
    // AI enabled
    aiEnabled,
    isLoadingAiEnabled,
    handleAiEnabledChange,
    // Provider
    provider,
    isLoadingProvider,
    handleProviderChange,
    // API key
    apiKeyInput,
    handleApiKeyInputChange,
    hasApiKey,
    isLoadingApiKey,
    isSavingApiKey,
    apiKeyValid,
    apiKeyValidating,
    apiKeyError,
    handleValidateApiKey,
    handleSaveApiKey,
    handleClearApiKey,
    // Ollama
    ollamaBaseUrl,
    setOllamaBaseUrl,
    isLoadingOllamaUrl,
    isSavingOllamaUrl,
    handleSaveOllamaUrl,
    ollamaStatus,
    ollamaModels,
    detectedBaseUrl,
    pullProgress,
    handlePullModel,
    handleCancelPull,
    // Inception
    inceptionMode,
    isLoadingInceptionMode,
    handleInceptionModeChange,
    // Model
    selectedModelId,
    modelBusy: isLoadingModel || isLoadingProvider || isLoadingAiEnabled,
    setIsLoadingModel,
    reloadModel,
    handleModelChange,
    // Behavior
    autonomyMode,
    isLoadingAutonomy,
    handleAutonomyChange,
    retentionMode,
    isLoadingRetention,
    handleRetentionChange,
    // Sub-tabs
    activeSubTab,
    setActiveSubTab,
  };
};

// ─── Component ────────────────────────────────────────────────────────────────

type SettingsAIProps = {
  setError: (error: string | null) => void;
  setNotice: (notice: string | null) => void;
};

export const SettingsAI = ({ setError, setNotice }: SettingsAIProps) => {
  const state = useAITabState(setError, setNotice);

  const canReloadOllama = state.provider === 'ollama' && isLoopback(state.detectedBaseUrl);
  const isKeyedProvider = state.provider !== 'ollama' && state.provider !== 'bonsai';

  const renderSubTabContent = () => {
    switch (state.activeSubTab) {
      case 'identity':
        return <SettingsMemoryTab setError={setError} setNotice={setNotice} availableTabs={['identity']} />;
      case 'knowledge':
        return <SettingsMemoryTab setError={setError} setNotice={setNotice} availableTabs={['memory']} />;
      case 'ai':
      default:
        return (
          <>
            {/* ── Provider ──────────────────────────────────────────────────── */}
            <SettingsSection title={t('Provider')}>
              <ProviderSelector
                provider={state.provider}
                loading={state.modelBusy || state.isSavingOllamaUrl}
                onChange={(v) => void state.handleProviderChange(v)}
              />
              <p className="text-[11px] text-muted-foreground">
                {state.provider === 'bonsai' ? (
                  t('Bonsai processes chat on this Mac. Opening Takt loads the selected model in the background.')
                ) : (
                  <>
                    {t('Sending a message shares the conversation, task context, note titles and attachments with {provider}.', { provider: isKeyedProvider ? t(PROVIDER_LABELS[state.provider]) : t('the configured Ollama server') })}
                    {isKeyedProvider && ' ' + t('The request also includes your assistant identity and memory.')}
                  </>
                )}
              </p>
            </SettingsSection>

            {/* ── API Key / Connection ──────────────────────────────────────── */}
            {state.provider === 'compatible' && !state.isLoadingProvider && <CompatibleServer />}
            {state.provider !== 'bonsai' && state.provider !== 'compatible' && <SettingsSection title={isKeyedProvider ? t('API Key') : t('Connection')}>
              <ApiKeyManager
                provider={state.provider}
                apiKeyInput={state.apiKeyInput}
                onApiKeyInputChange={state.handleApiKeyInputChange}
                hasApiKey={state.hasApiKey}
                isLoadingApiKey={state.isLoadingApiKey}
                isSavingApiKey={state.isSavingApiKey}
                apiKeyValid={state.apiKeyValid}
                apiKeyValidating={state.apiKeyValidating}
                apiKeyError={state.apiKeyError}
                onValidateApiKey={() => void state.handleValidateApiKey()}
                onSaveApiKey={() => void state.handleSaveApiKey()}
                onClearApiKey={() => void state.handleClearApiKey()}
                ollamaBaseUrl={state.ollamaBaseUrl}
                onOllamaBaseUrlChange={state.setOllamaBaseUrl}
                isLoadingOllamaUrl={state.isLoadingOllamaUrl}
                isSavingOllamaUrl={state.isSavingOllamaUrl || state.modelBusy}
                defaultOllamaBaseUrl={DEFAULT_OLLAMA_BASE_URL}
                onSaveOllamaUrl={() => state.handleSaveOllamaUrl()}
                ollamaStatus={state.ollamaStatus}
                detectedBaseUrl={state.detectedBaseUrl}
              />
            </SettingsSection>}

            {/* ── Inception Output Mode ──────────────────────────────────── */}
            {state.provider === 'inception' && (
              <SettingsSection title={t('Output Mode')}>
                <SettingsRow
                  label={t('Decoding strategy')}
                  hint={t('Diffusion mode refines multiple tokens in parallel for a unique streaming effect.')}
                  loading={state.isLoadingInceptionMode}
                >
                  <SegmentedControl
                    options={[
                      { value: 'streaming' as const, label: t('Streaming') },
                      { value: 'diffusion' as const, label: t('Diffusion') },
                    ]}
                    value={state.inceptionMode}
                    onChange={(v) => void state.handleInceptionModeChange(v as 'streaming' | 'diffusion')}
                  />
                </SettingsRow>
              </SettingsSection>
            )}

            {/* ── Model ─────────────────────────────────────────────────────── */}
            {state.provider !== 'compatible' && <SettingsSection title={t('Model')}>
              <ModelCatalogView
                provider={state.provider}
                selectedModelId={state.selectedModelId}
                loading={state.modelBusy || state.isSavingOllamaUrl}
                onReload={canReloadOllama ? state.reloadModel : undefined}
                onChange={(v) => void state.handleModelChange(v)}
                ollamaModels={state.ollamaModels}
                ollamaStatus={state.ollamaStatus}
                pullProgress={state.pullProgress}
                onPullModel={(m) => void state.handlePullModel(m)}
                onCancelPull={state.handleCancelPull}
              />
              {state.provider === 'bonsai' && state.selectedModelId && (
                <BonsaiInstaller key={state.selectedModelId} modelId={state.selectedModelId}
                  weightSize={state.selectedModelId === BONSAI_9B ? t('2.68 GB') : t('2.00 GB')}
                  loading={state.modelBusy} onReload={state.reloadModel}
                  onInstall={() => { setError(null); setNotice(null); }} />
              )}
            </SettingsSection>}

            {state.provider === 'bonsai' && state.selectedModelId && (
              <BonsaiGeneration supportsMtp={state.selectedModelId === BONSAI_9B}
                busy={state.modelBusy} onBusyChange={state.setIsLoadingModel} />
            )}

            {/* ── Behavior ──────────────────────────────────────────────────── */}
            <SettingsSection title={t('Behavior')}>
              <SettingsRow label={t('Autonomy')} loading={state.isLoadingAutonomy}>
                <SegmentedControl
                  options={[
                    { value: 'auto' as const, label: t('Auto') },
                    { value: 'confirm' as const, label: t('Confirm') },
                  ]}
                  value={state.autonomyMode}
                  onChange={(v) => void state.handleAutonomyChange(v as 'auto' | 'confirm')}
                />
              </SettingsRow>
              <SettingsRow label={t('Chat retention')} loading={state.isLoadingRetention}>
                <SegmentedControl
                  options={[
                    { value: 'session' as const, label: t('Session') },
                    { value: '30d' as const, label: t('30 days') },
                    { value: 'forever' as const, label: t('Forever') },
                  ]}
                  value={state.retentionMode}
                  onChange={(v) => void state.handleRetentionChange(v as 'session' | '30d' | 'forever')}
                />
              </SettingsRow>
            </SettingsSection>

          </>
        );
    }
  };

  return (
    <div role="tabpanel" id="settings-panel-ai" className="space-y-3">
      <SettingsSection title={t('Assistant')}>
        <SettingsRow
          label={t('Enable AI assistant')}
          hint={t('When off, the app works as a pure task manager. Chat history and memory are preserved.')}
          loading={state.isLoadingAiEnabled}
        >
          <SegmentedControl
            options={[
              { value: 'on' as const, label: t('On') },
              { value: 'off' as const, label: t('Off') },
            ]}
            value={state.aiEnabled ? 'on' : 'off'}
            disabled={state.modelBusy || state.isSavingOllamaUrl}
            onChange={(v) => void state.handleAiEnabledChange(v as 'on' | 'off')}
          />
        </SettingsRow>
      </SettingsSection>

      <AnimatePresence initial={false}>
        {state.aiEnabled && (
          <motion.div
            key="ai-config"
            variants={heightVariants}
            initial="initial"
            animate="animate"
            exit="exit"
            transition={{ duration: 0.08, ease: [0.25, 0.1, 0.25, 1] }}
            style={{ overflow: 'hidden' }}
          >
            <div className="space-y-3">
              <nav className="flex items-center gap-0.5" aria-label={t('Assistant sub-tabs')}>
                <button
                  type="button"
                  onClick={() => state.setActiveSubTab('ai')}
                  className={cn(
                    'relative rounded-md px-2.5 py-1.5 text-[12px] font-medium transition-colors',
                    state.activeSubTab === 'ai'
                      ? 'text-foreground'
                      : 'text-muted-foreground hover:text-foreground/80',
                  )}
                >
                  {state.activeSubTab === 'ai' && (
                    <motion.span layoutId="ai-sub-pill" className="absolute inset-0 rounded-md bg-accent" transition={PILL_SLIDE} aria-hidden="true" />
                  )}
                  <span className="relative">{t('AI')}</span>
                </button>
                <button
                  type="button"
                  onClick={() => state.setActiveSubTab('identity')}
                  className={cn(
                    'relative rounded-md px-2.5 py-1.5 text-[12px] font-medium transition-colors',
                    state.activeSubTab === 'identity'
                      ? 'text-foreground'
                      : 'text-muted-foreground hover:text-foreground/80',
                  )}
                >
                  {state.activeSubTab === 'identity' && (
                    <motion.span layoutId="ai-sub-pill" className="absolute inset-0 rounded-md bg-accent" transition={PILL_SLIDE} aria-hidden="true" />
                  )}
                  <span className="relative">{t('Identity')}</span>
                </button>
                <button
                  type="button"
                  onClick={() => state.setActiveSubTab('knowledge')}
                  className={cn(
                    'relative rounded-md px-2.5 py-1.5 text-[12px] font-medium transition-colors',
                    state.activeSubTab === 'knowledge'
                      ? 'text-foreground'
                      : 'text-muted-foreground hover:text-foreground/80',
                  )}
                >
                  {state.activeSubTab === 'knowledge' && (
                    <motion.span layoutId="ai-sub-pill" className="absolute inset-0 rounded-md bg-accent" transition={PILL_SLIDE} aria-hidden="true" />
                  )}
                  <span className="relative">{t('Knowledge')}</span>
                </button>
              </nav>
              <AnimatePresence mode="wait" initial={false}>
                <motion.div
                  key={state.activeSubTab}
                  className="space-y-3"
                  variants={fadeVariants}
                  initial="initial"
                  animate="animate"
                  exit="exit"
                  transition={{ duration: 0.1 }}
                >
                  {renderSubTabContent()}
                </motion.div>
              </AnimatePresence>
            </div>
          </motion.div>
        )}
      </AnimatePresence>
    </div>
  );
};
