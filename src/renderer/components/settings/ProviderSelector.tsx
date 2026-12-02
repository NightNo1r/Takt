import { t } from '../../lib/i18n';
import { SettingsRow } from './SettingsRow';
import { SettingsSelect } from './SettingsSelect';

export type ProviderType = 'openrouter' | 'openai' | 'anthropic' | 'ollama' | 'inception' | 'bonsai' | 'compatible';

const PROVIDER_OPTIONS: { value: ProviderType; label: string }[] = [
  { value: 'openrouter', label: 'OpenRouter' },
  { value: 'openai', label: 'OpenAI' },
  { value: 'compatible', label: 'OpenAI-compatible server (LM Studio, custom)' },
  { value: 'anthropic', label: 'Anthropic' },
  { value: 'bonsai', label: 'Bonsai (on this Mac)' },
  { value: 'ollama', label: 'Ollama (local) (experimental)' },
  { value: 'inception', label: 'Inception Labs (experimental)' },
];

type ProviderSelectorProps = {
  provider: ProviderType;
  loading: boolean;
  onChange: (value: string) => void;
};

export const ProviderSelector = ({ provider, loading, onChange }: ProviderSelectorProps) => (
  <SettingsRow label={t('AI provider')} loading={loading}>
    <SettingsSelect
      options={PROVIDER_OPTIONS.map(option => ({ ...option, label: t(option.label) }))}
      value={provider}
      onChange={onChange}
      disabled={loading}
      aria-label={t('AI provider')}
    />
  </SettingsRow>
);
