import { t } from '../../lib/i18n';

const INVALID_CAPTURE = 'The model could not produce a valid capture. ';

// Tauri wraps native messages in Error. Keep provider diagnostics alongside the translation.
export function captureError(message: string): string {
  const raw = message.replace(/^Error: /, '');
  if (raw.startsWith(INVALID_CAPTURE)) {
    return t('The model could not produce a valid capture. {reason}', { reason: t(raw.slice(INVALID_CAPTURE.length)) });
  }
  return t(raw);
}
