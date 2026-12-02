import { t } from '../../lib/i18n';
import { useEffect, useState } from 'react';
import type { CompatibleConfig } from '../../../types/ipc';
import { getUntask } from '../../lib/untask';
import { Button } from '../ui/button';
import { Input } from '../ui/input';
import { SettingsSelect } from './SettingsSelect';
import { SettingsSection } from './SettingsSection';

export function CompatibleServer() {
  const [saved, setSaved] = useState<CompatibleConfig | null>(null);
  const [baseUrl, setBaseUrl] = useState('');
  const [modelId, setModelId] = useState('');
  const [apiKey, setApiKey] = useState<string>();
  const [models, setModels] = useState<string[]>([]);
  const [busy, setBusy] = useState(true);
  const [message, setMessage] = useState('');

  useEffect(() => {
    let active = true;
    getUntask().chat.getCompatibleConfig().then(config => {
      if (active) {
        setBaseUrl(config.baseUrl);
        setModelId(config.modelId);
        setSaved(config);
      }
    }).catch(error => { if (active) { setMessage(String(error)); } })
      .finally(() => { if (active) { setBusy(false); } });
    return () => { active = false; };
  }, []);

  // A draft credential and discovered models belong to the URL where they were entered.
  function changeUrl(value: string) {
    setBaseUrl(value);
    setApiKey(undefined);
    setModelId(value === saved?.baseUrl ? saved.modelId : '');
    setModels([]);
    setMessage('');
  }

  async function submit(action: 'discover' | 'save' | 'probe') {
    const endpoint = { baseUrl: baseUrl.trim(), ...(apiKey === undefined ? {} : { apiKey }) };
    setBusy(true);
    setMessage('');
    try {
      if (action === 'discover') {
        const ids = await getUntask().chat.discoverModels(endpoint);
        setModels(ids);
        if (!modelId && ids.length > 0) { setModelId(ids[0]); }
        setMessage(ids.length ? t('Connected. Models available: {count}.', { count: ids.length }) : t('Connected. Enter a model ID manually.'));
      } else if (action === 'probe') {
        await getUntask().chat.probeCapture({ ...endpoint, modelId: modelId.trim() });
        setMessage(t('Quick Capture parsed a sample task and its deadline.'));
      } else {
        const config = await getUntask().chat.saveCompatibleConfig({ ...endpoint, modelId: modelId.trim() });
        setSaved(config);
        setBaseUrl(config.baseUrl);
        setModelId(config.modelId);
        setApiKey(undefined);
        setMessage(t('Server and model saved.'));
      }
    } catch (error) {
      setMessage(String(error));
    } finally {
      setBusy(false);
    }
  }

  const storedKey = saved?.hasKey && baseUrl === saved.baseUrl;
  return (
    <SettingsSection title={t('Connection')}>
      <fieldset disabled={busy} className="space-y-2 px-2 py-2 text-[12px]">
        <label className="block">{t('Base URL')}
          <Input aria-label={t('Base URL')} value={baseUrl} onChange={event => changeUrl(event.target.value)}
            placeholder="http://localhost:1234/v1" type="url" />
        </label>
        <label className="block">{t('API key (optional)')}
          <Input aria-label={t('API key')} type="password" autoComplete="off" value={apiKey ?? ''}
            placeholder={storedKey && apiKey === undefined ? t('Saved in Keychain') : t('Optional')}
            onChange={event => setApiKey(event.target.value || undefined)} />
        </label>
        {storedKey && <Button size="sm" variant="outline" type="button" disabled={apiKey === ''}
          onClick={() => { setApiKey(''); setMessage(t('Save the server to remove its key.')); }}>{t('Remove saved key')}</Button>}
        <Button size="sm" variant="outline" type="button" disabled={!baseUrl.trim()}
          onClick={() => void submit('discover')}>{t('Discover models')}</Button>
        {models.length > 0 && <SettingsSelect aria-label={t('Discovered models')}
          value={models.includes(modelId) ? modelId : ''}
          options={[{ value: '', label: t('Enter a model ID manually') }, ...models.map(id => ({ value: id, label: id }))]}
          onChange={setModelId} />}
        <label className="block">{t('Model ID')}
          <Input aria-label={t('Model ID')} value={modelId}
            onChange={event => setModelId(event.target.value)} placeholder={t('Enter the model ID from your server')} />
        </label>
        <Button size="sm" variant="outline" type="button" disabled={!baseUrl.trim() || !modelId.trim()}
          onClick={() => void submit('probe')}>{t('Test Quick Capture')}</Button>
        <Button size="sm" type="button" disabled={!baseUrl.trim() || !modelId.trim()}
          onClick={() => void submit('save')}>{t('Save server')}</Button>
      </fieldset>
      {message && <p role="status" className="px-2 py-1 text-[11px] text-muted-foreground">{message}</p>}
    </SettingsSection>
  );
}
