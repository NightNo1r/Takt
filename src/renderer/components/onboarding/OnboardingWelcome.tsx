import { t } from '../../lib/i18n';
import { LanguageSwitch } from '../LanguageSwitch';
import { TaktPulse } from '../TaktPulse';
import { Button } from '../ui/button';
import { useOnboardingAnimation, useOnboardingEnterKey } from './onboarding-shared';

type OnboardingWelcomeProps = {
  onNext: () => void;
  isActive: boolean;
};

export const OnboardingWelcome = ({ onNext, isActive }: OnboardingWelcomeProps) => {
  const { Wrapper, Card, staggerProps, cardProps } = useOnboardingAnimation(isActive);

  // Native button activation should change the language without advancing the wizard.
  useOnboardingEnterKey(onNext, isActive, { ignoreSelector: 'button' });

  return (
    <Wrapper {...staggerProps} className="flex flex-col items-center gap-3">
      <Card {...cardProps} className="bg-background px-6 py-2">
        <TaktPulse size={48} className="text-muted-foreground" />
      </Card>

      <Card {...cardProps} className="flex flex-col items-center gap-3 bg-background px-4 text-center">
        <h1 className="text-5xl font-normal tracking-tight text-foreground">Takt</h1>
        <p className="text-[13px] text-muted-foreground leading-relaxed">
          {t('A quiet place to get things done.')}
        </p>
      </Card>

      <Card {...cardProps} className="flex items-center gap-3 pt-2">
        <LanguageSwitch />
        <Button onClick={onNext} size="sm" className="h-8 px-6 text-[12px]">
          {t('Get Started')}
        </Button>
      </Card>
    </Wrapper>
  );
};
