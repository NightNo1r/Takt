import { t } from '../../lib/i18n';
import type { OllamaPullProgressPayload } from '../../../types/ipc';
import type { OllamaConnectionStatus } from './ApiKeyManager';
import { SettingsRow } from './SettingsRow';
import { SettingsSelect } from './SettingsSelect';

import type { ProviderType } from './ProviderSelector';

type CostTier = 'free' | 'cheap' | 'moderate' | 'premium';

type CuratedModel = {
  id: string;
  name: string;
  provider: ProviderType;
  costTier: CostTier;
  capabilities: ('tools' | 'vision' | 'reasoning')[];
  isDefault?: boolean;
  isRecommended?: boolean;
};

// ─── Static curated model list (mirrors main/ai/models.ts) ───────────────────

export const BONSAI_9B = 'ternary-bonsai-2-9b';

const CURATED_MODELS: readonly CuratedModel[] = [
  {
    id: BONSAI_9B,
    name: 'Ternary Bonsai 2 9B (PQ2_0)',
    provider: 'bonsai',
    costTier: 'free',
    capabilities: ['tools'],
    isDefault: true,
  },
  {
    id: 'ternary-bonsai-2-9b-ptq1_0',
    name: 'Ternary Bonsai 2 9B (PTQ1_0)',
    provider: 'bonsai',
    costTier: 'free',
    capabilities: ['tools'],
  },
  {
    id: 'openai/gpt-5-mini',
    name: 'GPT-5 Mini',
    provider: 'openrouter',
    costTier: 'cheap',
    capabilities: ['tools', 'vision'],
    isDefault: true,
    isRecommended: true,
  },
  {
    id: 'gpt-4o-mini',
    name: 'GPT-4o Mini',
    provider: 'openai',
    costTier: 'cheap',
    capabilities: ['tools', 'vision'],
    isDefault: true,
    isRecommended: true,
  },
  {
    id: 'openai/gpt-4.1-mini',
    name: 'GPT-4.1 Mini',
    provider: 'openrouter',
    costTier: 'moderate',
    capabilities: ['tools', 'vision', 'reasoning'],
    isRecommended: true,
  },
  {
    id: 'gpt-4o',
    name: 'GPT-4o',
    provider: 'openai',
    costTier: 'moderate',
    capabilities: ['tools', 'vision', 'reasoning'],
    isRecommended: true,
  },
  {
    id: 'anthropic/claude-sonnet-4-6',
    name: 'Claude Sonnet 4.6',
    provider: 'openrouter',
    costTier: 'moderate',
    capabilities: ['tools', 'vision', 'reasoning'],
    isRecommended: true,
  },
  {
    id: 'claude-sonnet-4-6',
    name: 'Claude Sonnet 4.6',
    provider: 'anthropic',
    costTier: 'moderate',
    capabilities: ['tools', 'vision', 'reasoning'],
    isDefault: true,
    isRecommended: true,
  },
  {
    id: 'anthropic/claude-haiku-4-5',
    name: 'Claude Haiku 4.5',
    provider: 'openrouter',
    costTier: 'cheap',
    capabilities: ['tools'],
    isRecommended: true,
  },
  {
    id: 'claude-haiku-4-5-20251001',
    name: 'Claude Haiku 4.5',
    provider: 'anthropic',
    costTier: 'cheap',
    capabilities: ['tools'],
    isRecommended: true,
  },
  {
    id: 'google/gemini-3-flash-preview',
    name: 'Gemini 3 Flash',
    provider: 'openrouter',
    costTier: 'cheap',
    capabilities: ['tools', 'vision', 'reasoning'],
    isRecommended: true,
  },
  {
    id: 'google/gemini-3.1-flash-lite-preview',
    name: 'Gemini 3.1 Flash Lite (Preview)',
    provider: 'openrouter',
    costTier: 'cheap',
    capabilities: ['tools', 'vision', 'reasoning'],
    isRecommended: true,
  },
  {
    id: 'minimax/minimax-m2.5',
    name: 'MiniMax m2.5',
    provider: 'openrouter',
    costTier: 'cheap',
    capabilities: ['tools', 'vision', 'reasoning'],
    isRecommended: true,
  },
  {
    id: 'z-ai/glm-5',
    name: 'GLM-5',
    provider: 'openrouter',
    costTier: 'cheap',
    capabilities: ['tools', 'reasoning'],
    isRecommended: true,
  },
  {
    id: 'moonshotai/kimi-k2.5',
    name: 'Kimi k2.5',
    provider: 'openrouter',
    costTier: 'cheap',
    capabilities: ['tools', 'vision', 'reasoning'],
    isRecommended: true,
  },
  {
    id: 'inception/mercury-2',
    name: 'Mercury 2',
    provider: 'openrouter',
    costTier: 'cheap',
    capabilities: ['tools', 'reasoning'],
    isRecommended: true,
  },
  {
    id: 'mercury-2',
    name: 'Mercury 2',
    provider: 'inception',
    costTier: 'cheap',
    capabilities: ['tools', 'reasoning'],
    isDefault: true,
    isRecommended: true,
  },
  {
    id: 'mercury-coder-small',
    name: 'Mercury Coder Small',
    provider: 'inception',
    costTier: 'cheap',
    capabilities: ['tools'],
  },
];

const COST_TIER_LABEL: Record<CostTier, string> = {
  free: 'Free',
  cheap: '$',
  moderate: '$$',
  premium: '$$$',
};

// ─── Helpers ──────────────────────────────────────────────────────────────────

export const getCuratedModelsForProvider = (provider: ProviderType): CuratedModel[] =>
  CURATED_MODELS.filter((m) => m.provider === provider);

const buildModelLabel = (model: CuratedModel): string => {
  const caps: string[] = [];
  if (model.capabilities.includes('tools')) { caps.push(t('tools')); }
  if (model.capabilities.includes('vision')) { caps.push(t('vision')); }
  if (model.capabilities.includes('reasoning')) { caps.push(t('reasoning')); }
  const capStr = caps.length > 0 ? ` · ${caps.join(', ')}` : '';
  const costStr = ` · ${t(COST_TIER_LABEL[model.costTier])}`;
  return `${model.name}${capStr}${costStr}`;
};

export const buildModelOptions = (
  provider: ProviderType,
  selectedModelId: string | null,
) => {
  const providerModels = getCuratedModelsForProvider(provider);
  if (providerModels.length > 0) {
    if (provider === 'openrouter') {
      const topIds = [
        'anthropic/claude-haiku-4-5',
        'google/gemini-3.1-flash-lite-preview',
        'openai/gpt-4.1-mini',
      ];

      const recommendedModels = providerModels.filter(m => topIds.includes(m.id));
      const recommendedSorted = recommendedModels.sort((a, b) => topIds.indexOf(a.id) - topIds.indexOf(b.id));

      const otherModels = providerModels.filter(m => !topIds.includes(m.id));

      return [
        {
          label: t('Recommended'),
          options: recommendedSorted.map(m => ({ value: m.id, label: buildModelLabel(m) }))
        },
        {
          label: t('Other'),
          options: otherModels.map(m => ({ value: m.id, label: buildModelLabel(m) }))
        }
      ];
    }

    return providerModels.map((m) => ({
      value: m.id,
      label: buildModelLabel(m),
    }));
  }
  return [{ value: selectedModelId ?? '', label: selectedModelId ?? '' }];
};

// ─── Ollama model types ───────────────────────────────────────────────────────

export type OllamaModelOption = {
  name: string;
  parameterSize: string;
  supportsTools?: boolean;
};

type OllamaStatus = OllamaConnectionStatus;

// ─── Recommended Ollama models ───────────────────────────────────────────────

const RECOMMENDED_OLLAMA_MODELS: readonly { name: string; size: string }[] = [
  { name: 'llama3.1:8b', size: '8B' },
  { name: 'llama3-groq-tool-use:8b', size: '8B' },
  { name: 'mistral:7b', size: '7B' },
  { name: 'qwen3:8b', size: '8B' },
  { name: 'qwen3:14b', size: '14B' },
  { name: 'mistral-small3:24b', size: '24B' },
  { name: 'qwen3:30b-a3b', size: '30B MoE' },
  { name: 'mixtral:8x7b', size: '47B MoE' },
];

const NOOP_PULL_MODEL = (_model: string): void => {
  void _model;
};
const NOOP_CANCEL_PULL = (): void => {
  return;
};

const MIN_PARAMETER_SIZE_BILLIONS = 7;

const isModelLargeEnough = (modelName: string): boolean => {
  const match = modelName.match(/:?(\d+)[bB](?:\s|$|:)/);
  if (!match) return true;
  const billions = parseInt(match[1], 10);
  return billions >= MIN_PARAMETER_SIZE_BILLIONS;
};

const isModelInstalled = (modelName: string, installedModels: OllamaModelOption[]): boolean =>
  installedModels.some(
    (m) => m.name === modelName || m.name === `${modelName}:latest` || m.name.startsWith(`${modelName}:`),
  );

type LocalSelection = {
  selectedModelId: string | null;
  loading: boolean;
  onChange: (modelId: string) => void;
  onReload?: () => void;
};

// Native radios expose the active model to keyboard and assistive technology.
function LocalModelChoices({
  models, selectedModelId, loading, onChange, onReload,
}: LocalSelection & { models: { value: string; label: string }[] }) {
  if (models.length === 0) { return null; }
  return (
    <fieldset aria-label={t('Local models')} aria-busy={loading} disabled={loading} className="flex flex-wrap items-center gap-3">
      <div className="grid gap-1">
        {models.map(({ value, label }) => (
          <label key={value} className="flex cursor-pointer items-center gap-2 text-[12px]">
            <input type="radio" name="local-model" value={value}
              checked={value === selectedModelId} onChange={() => onChange(value)} />
            {label}
          </label>
        ))}
      </div>
      {onReload && (
        <button type="button" onClick={onReload} disabled={!models.some(m => m.value === selectedModelId)}
          className="rounded border border-border px-2 py-1 text-[12px] disabled:opacity-50">
          {loading ? t('Loading…') : t('Reload model')}
        </button>
      )}
    </fieldset>
  );
}

// ─── Ollama model view ───────────────────────────────────────────────────────

const OllamaModelView = ({
  ollamaStatus,
  ollamaModels,
  selectedModelId,
  onChange,
  onReload,
  loading,
  pullProgress,
  onPullModel,
  onCancelPull,
}: LocalSelection & {
  ollamaStatus: OllamaStatus;
  ollamaModels: OllamaModelOption[];
  pullProgress: OllamaPullProgressPayload | null;
  onPullModel: (model: string) => void;
  onCancelPull: () => void;
}) => {
  if (ollamaStatus === 'loading') {
    return (
      <p className="text-[11px] text-muted-foreground">
        {t('Detecting Ollama...')}
      </p>
    );
  }

  if (ollamaStatus === 'not_installed') {
    return (
      <p className="text-[11px] text-muted-foreground">
        {t('Ollama is not installed.')}{' '}
        <a
          href="https://ollama.com/download"
          target="_blank"
          rel="noopener noreferrer"
          className="underline underline-offset-2 hover:text-foreground"
        >
          {t('Download Ollama')}
        </a>
      </p>
    );
  }

  if (ollamaStatus === 'not_running') {
    return (
      <p className="text-[11px] text-muted-foreground">
        {t('Ollama is installed but not running. Start it to continue.')}
      </p>
    );
  }

  const isPulling = pullProgress !== null && pullProgress.status !== 'success' && pullProgress.status !== 'error';

  const uninstalledRecommended = RECOMMENDED_OLLAMA_MODELS.filter(
    (r) => !isModelInstalled(r.name, ollamaModels),
  );

  const installed = ollamaModels.map(model => ({
    value: model.name,
    label: model.parameterSize ? `${model.name} (${model.parameterSize})` : model.name,
  }));

  return (
    <div className="grid gap-2">
      <div className="flex items-center gap-3 text-right">
        {selectedModelId &&
          ollamaModels.some((m) => m.name === selectedModelId && !isModelLargeEnough(m.name)) && (
            <span className="text-[10px] leading-tight text-amber-400/80">
              {t('Too small for reliable tool use.')}<br />{t('Try llama3.1:8b')}
            </span>
          )}
        {selectedModelId &&
          ollamaModels.some((m) => m.name === selectedModelId && isModelLargeEnough(m.name) && m.supportsTools === false) && (
            <span className="text-[10px] leading-tight text-amber-400/80">
              {t('Doesn\'t support tools.')}<br />{t('Try llama3.1:8b')}
            </span>
          )}
        {pullProgress && (
          <div className="flex flex-col items-end gap-1 min-w-[140px]">
            <div className="flex items-center gap-2">
              <span className="text-[10px] text-muted-foreground/60 whitespace-nowrap">
                {pullProgress.status === 'success'
                  ? t('{model} pulled', { model: pullProgress.model })
                  : pullProgress.status === 'error'
                    ? pullProgress.error ?? t('Pull failed')
                    : pullProgress.percent != null
                      ? t('Pulling {model}… {percent}%', { model: pullProgress.model, percent: pullProgress.percent })
                      : `${pullProgress.status}…`}
              </span>
              {isPulling && (
                <button
                  type="button"
                  onClick={onCancelPull}
                  className="text-[10px] text-muted-foreground/50 hover:text-foreground transition-colors underline underline-offset-2"
                >
                  {t('Cancel')}
                </button>
              )}
            </div>
            {typeof pullProgress.percent === 'number' && (
              <div className="h-1 w-full rounded-full bg-muted overflow-hidden">
                <div
                  className="h-full rounded-full bg-foreground/60 transition-all duration-300"
                  style={{ width: `${pullProgress.percent}%` }}
                />
              </div>
            )}
          </div>
        )}
      </div>

      <LocalModelChoices models={installed} selectedModelId={selectedModelId}
        loading={loading || isPulling} onChange={onChange} onReload={onReload} />
      {uninstalledRecommended.length > 0 && (
        <select value="" aria-label={t('Download Ollama model')}
          onChange={event => onPullModel(event.target.value)} disabled={loading || isPulling}
          className="h-7 rounded-md border border-border/60 bg-transparent px-2 text-[11px] disabled:opacity-60">
          <option value="" disabled>{t('Download a model…')}</option>
          {uninstalledRecommended.map(model => (
            <option key={model.name} value={model.name}>{model.name} · {model.size}</option>
          ))}
        </select>
      )}
    </div>
  );
};

// ─── Component ────────────────────────────────────────────────────────────────

type ModelCatalogViewProps = LocalSelection & {
  provider: ProviderType;
  ollamaModels?: OllamaModelOption[];
  ollamaStatus?: OllamaStatus;
  pullProgress?: OllamaPullProgressPayload | null;
  onPullModel?: (model: string) => void;
  onCancelPull?: () => void;
};

export const ModelCatalogView = ({
  provider,
  selectedModelId,
  loading,
  onChange,
  onReload,
  ollamaModels,
  ollamaStatus,
  pullProgress,
  onPullModel,
  onCancelPull,
}: ModelCatalogViewProps) => {
  if (provider === 'ollama') {
    return (
      <SettingsRow label={t('Active model')} loading={loading}>
        <OllamaModelView
          ollamaStatus={ollamaStatus ?? 'loading'}
          ollamaModels={ollamaModels ?? []}
          selectedModelId={selectedModelId}
          onChange={onChange}
          onReload={onReload}
          loading={loading}
          pullProgress={pullProgress ?? null}
          onPullModel={onPullModel ?? NOOP_PULL_MODEL}
          onCancelPull={onCancelPull ?? NOOP_CANCEL_PULL}
        />
      </SettingsRow>
    );
  }

  if (provider === 'bonsai') {
    const models = getCuratedModelsForProvider(provider).map(model => ({ value: model.id, label: model.name }));
    return (
      <SettingsRow label={t('Active model')}>
        <LocalModelChoices models={models} selectedModelId={selectedModelId}
          loading={loading} onChange={onChange} onReload={onReload} />
      </SettingsRow>
    );
  }

  const modelOptions = buildModelOptions(provider, selectedModelId);

  return (
    <SettingsRow label={t('Active model')} loading={loading}>
      <SettingsSelect
        options={modelOptions}
        value={selectedModelId ?? ''}
        onChange={onChange}
        disabled={loading}
        aria-label={t('AI model')}
        className="max-w-[260px]"
      />
    </SettingsRow>
  );
};
