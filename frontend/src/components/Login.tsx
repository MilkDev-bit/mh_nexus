import { useEffect, useState, type FormEvent, type ReactNode } from 'react';
import { useQueryClient } from '@tanstack/react-query';
import QRCode from 'qrcode';
import { api, ApiError } from '../api/client';
import { EnrollInfo, LoginStep, SessionIssued, type LoginStage } from '../api/schemas';
import { useSession } from '../stores/session';

/**
 * Inicio de sesión por etapas:
 *   correo + contraseña → [contraseña nueva] → [alta de app autenticadora | código] → sesión.
 * El servidor decide la etapa; esta pantalla solo la sigue.
 */

const WEAK: Record<string, string> = {
  muy_corta: 'Usa al menos 12 caracteres. Una frase de varias palabras es lo más fácil de recordar.',
  muy_larga: 'Máximo 128 caracteres.',
  demasiado_comun: 'Esa contraseña es demasiado común. Elige otra.',
  contiene_tu_correo: 'No uses tu correo dentro de la contraseña.',
  contiene_tu_nombre: 'No uses tu nombre dentro de la contraseña.',
  igual_a_la_temporal: 'La contraseña nueva debe ser distinta de la temporal.',
};

function authMessage(e: unknown): string {
  if (e instanceof ApiError) {
    if (e.code === 'credenciales_invalidas')
      return 'Correo o contraseña incorrectos, o la cuenta está bloqueada temporalmente (15 minutos tras 5 intentos fallidos).';
    if (e.code === 'reto_invalido') return 'El paso expiró o se usó demasiadas veces. Vuelve a iniciar sesión.';
    if (e.code === 'codigo_invalido') return 'Código incorrecto o ya usado. Espera el siguiente código de tu app e inténtalo de nuevo.';
    if (e.code === 'contrasena_debil') return WEAK[e.detail ?? ''] ?? 'La contraseña no cumple la política.';
    if (e.status === 503) return 'El servidor no tiene configurada la llave del segundo factor (MH_AUTH_MASTER_KEY).';
  }
  return 'No se pudo completar. Intenta de nuevo.';
}

type Step =
  | { kind: 'password' }
  | { kind: LoginStage; challenge: string }
  | { kind: 'recovery_codes'; codes: string[]; token: string };

function Shell({ title, children }: { title: string; children: ReactNode }) {
  return (
    <main className="center">
      <section className="card login" aria-labelledby="login-title">
        <p className="brand">MH Nexus</p>
        <h1 id="login-title">{title}</h1>
        {children}
      </section>
    </main>
  );
}

export function Login() {
  const setToken = useSession((s) => s.setToken);
  const qc = useQueryClient();
  const [step, setStep] = useState<Step>({ kind: 'password' });
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  const enter = (token: string) => {
    qc.clear();
    setToken(token);
  };
  const restart = () => {
    setError(null);
    setStep({ kind: 'password' });
  };
  const run = async (fn: () => Promise<void>) => {
    setBusy(true);
    setError(null);
    try {
      await fn();
    } catch (e) {
      setError(authMessage(e));
      if (e instanceof ApiError && e.code === 'reto_invalido') setStep({ kind: 'password' });
    } finally {
      setBusy(false);
    }
  };
  const next = (s: { challenge: string; next: LoginStage }) => setStep({ kind: s.next, challenge: s.challenge });
  const alert = error && <p role="alert" className="error">{error}</p>;

  switch (step.kind) {
    case 'password':
      return (
        <Shell title="Iniciar sesión">
          <PasswordForm
            busy={busy}
            onSubmit={(email, password) =>
              run(async () =>
                next(await api('/api/v1/auth/login', LoginStep, { method: 'POST', body: { email, password }, company: false, auth: false })),
              )
            }
          />
          {alert}
          <DevTokenLogin onToken={enter} />
        </Shell>
      );
    case 'change_password':
      return (
        <Shell title="Crea tu contraseña">
          <p className="small muted">
            Entraste con una contraseña temporal. Elige una nueva de al menos 12 caracteres; una frase de varias palabras es más
            segura y fácil de recordar. No hace falta mezclar símbolos.
          </p>
          <NewPasswordForm
            busy={busy}
            onSubmit={(new_password) =>
              run(async () =>
                next(
                  await api('/api/v1/auth/password', LoginStep, {
                    method: 'POST',
                    body: { challenge: step.challenge, new_password },
                    company: false,
                    auth: false,
                  }),
                ),
              )
            }
          />
          {alert}
        </Shell>
      );
    case 'enroll':
      return (
        <Shell title="Activa tu segundo factor">
          <Enroll
            challenge={step.challenge}
            busy={busy}
            onError={(e) => setError(authMessage(e))}
            onSubmit={(code) =>
              run(async () => {
                const s = await api('/api/v1/auth/mfa', SessionIssued, {
                  method: 'POST',
                  body: { challenge: step.challenge, code },
                  company: false,
                  auth: false,
                });
                setStep({ kind: 'recovery_codes', codes: s.recovery_codes ?? [], token: s.token });
              })
            }
          />
          {alert}
          <button className="ghost" onClick={restart}>Cancelar</button>
        </Shell>
      );
    case 'mfa':
      return (
        <Shell title="Verificación en dos pasos">
          <MfaForm
            busy={busy}
            onSubmit={(input) =>
              run(async () => {
                const s = await api('/api/v1/auth/mfa', SessionIssued, {
                  method: 'POST',
                  body: { challenge: step.challenge, ...input },
                  company: false,
                  auth: false,
                });
                enter(s.token);
              })
            }
          />
          {alert}
          <button className="ghost" onClick={restart}>Cancelar</button>
        </Shell>
      );
    case 'recovery_codes':
      return (
        <Shell title="Guarda tus códigos de recuperación">
          <p className="small">
            Si pierdes tu teléfono, cada código te deja entrar <strong>una sola vez</strong>. Guárdalos en un lugar seguro (por
            ejemplo, tu gestor de contraseñas). <strong>No se volverán a mostrar.</strong>
          </p>
          <ol className="codes" data-testid="recovery-codes">
            {step.codes.map((c) => (
              <li key={c}><code>{c}</code></li>
            ))}
          </ol>
          <button onClick={() => void navigator.clipboard?.writeText(step.codes.join('\n')).catch(() => undefined)} className="ghost">
            Copiar códigos
          </button>
          <button onClick={() => enter(step.token)}>Ya los guardé, entrar</button>
        </Shell>
      );
  }
}

function PasswordForm({ busy, onSubmit }: { busy: boolean; onSubmit: (email: string, password: string) => void }) {
  const [email, setEmail] = useState('');
  const [password, setPassword] = useState('');
  const submit = (e: FormEvent) => {
    e.preventDefault();
    onSubmit(email.trim(), password);
  };
  return (
    <form className="login" onSubmit={submit}>
      <label>
        Correo
        <input type="email" autoComplete="username" value={email} onChange={(e) => setEmail(e.target.value)} required />
      </label>
      <label>
        Contraseña
        <input type="password" autoComplete="current-password" value={password} onChange={(e) => setPassword(e.target.value)} required />
      </label>
      <button type="submit" disabled={busy}>Continuar</button>
    </form>
  );
}

function NewPasswordForm({ busy, onSubmit }: { busy: boolean; onSubmit: (pw: string) => void }) {
  const [pw, setPw] = useState('');
  const [again, setAgain] = useState('');
  const [mismatch, setMismatch] = useState(false);
  const submit = (e: FormEvent) => {
    e.preventDefault();
    if (pw !== again) return setMismatch(true);
    setMismatch(false);
    onSubmit(pw);
  };
  return (
    <form className="login" onSubmit={submit}>
      <label>
        Contraseña nueva
        <input type="password" autoComplete="new-password" value={pw} onChange={(e) => setPw(e.target.value)} minLength={12} maxLength={128} required />
      </label>
      <label>
        Repite la contraseña nueva
        <input type="password" autoComplete="new-password" value={again} onChange={(e) => setAgain(e.target.value)} required />
      </label>
      <span className="small muted" aria-live="polite">{[...pw].length} / 12 caracteres mínimo</span>
      {mismatch && <p role="alert" className="error">Las contraseñas no coinciden.</p>}
      <button type="submit" disabled={busy}>Guardar y continuar</button>
    </form>
  );
}

function CodeInput({ value, onChange }: { value: string; onChange: (v: string) => void }) {
  return (
    <label>
      Código de 6 dígitos
      <input
        inputMode="numeric"
        autoComplete="one-time-code"
        pattern="[0-9 ]{6,7}"
        maxLength={7}
        value={value}
        onChange={(e) => onChange(e.target.value)}
        required
      />
    </label>
  );
}

// Una sola petición por reto: cada llamada genera un secreto nuevo en el
// servidor, y un doble montaje (StrictMode, re-render) dejaría en pantalla un
// QR distinto del guardado.
const enrollRequests = new Map<string, Promise<{ secret: string; otpauth_uri: string }>>();
function startEnroll(challenge: string) {
  let p = enrollRequests.get(challenge);
  if (!p) {
    p = api('/api/v1/auth/mfa/enroll', EnrollInfo, { method: 'POST', body: { challenge }, company: false, auth: false });
    enrollRequests.set(challenge, p);
    p.catch(() => enrollRequests.delete(challenge));
  }
  return p;
}

function Enroll({
  challenge,
  busy,
  onSubmit,
  onError,
}: {
  challenge: string;
  busy: boolean;
  onSubmit: (code: string) => void;
  onError: (e: unknown) => void;
}) {
  const [info, setInfo] = useState<{ secret: string; qr: string } | null>(null);
  const [code, setCode] = useState('');
  useEffect(() => {
    let live = true;
    startEnroll(challenge)
      .then(async (r) => {
        const qr = await QRCode.toDataURL(r.otpauth_uri, { margin: 1, width: 200, errorCorrectionLevel: 'M' });
        if (live) setInfo({ secret: r.secret, qr });
      })
      .catch((e: unknown) => live && onError(e));
    return () => {
      live = false;
    };
    // Solo al montar: regenerar el secreto invalidaría el QR mostrado.
  }, [challenge]);
  return (
    <>
      <p className="small">
        MH Nexus pide un código de tu teléfono en cada inicio de sesión. Escanea el código con una app autenticadora (Google
        Authenticator, Microsoft Authenticator, 1Password…) y escribe el código que aparece.
      </p>
      {info ? (
        <>
          <img src={info.qr} alt="Código QR para tu app autenticadora" width={200} height={200} className="qr" />
          <details>
            <summary>¿No puedes escanear? Escribe la clave a mano</summary>
            <code data-testid="totp-secret" className="secret-text">{info.secret.match(/.{1,4}/g)?.join(' ')}</code>
          </details>
        </>
      ) : (
        <p aria-busy="true">Generando código…</p>
      )}
      <form
        className="login"
        onSubmit={(e) => {
          e.preventDefault();
          onSubmit(code);
        }}
      >
        <CodeInput value={code} onChange={setCode} />
        <button type="submit" disabled={busy || !info}>Activar</button>
      </form>
    </>
  );
}

function MfaForm({ busy, onSubmit }: { busy: boolean; onSubmit: (input: { code: string } | { recovery_code: string }) => void }) {
  const [useRecovery, setUseRecovery] = useState(false);
  const [value, setValue] = useState('');
  return (
    <form
      className="login"
      onSubmit={(e) => {
        e.preventDefault();
        onSubmit(useRecovery ? { recovery_code: value } : { code: value });
      }}
    >
      {useRecovery ? (
        <label>
          Código de recuperación
          <input autoComplete="off" value={value} onChange={(e) => setValue(e.target.value)} placeholder="XXXXX-XXXXX" required />
        </label>
      ) : (
        <>
          <p className="small muted">Abre tu app autenticadora y escribe el código de MH Nexus.</p>
          <CodeInput value={value} onChange={setValue} />
        </>
      )}
      <button type="submit" disabled={busy}>Verificar</button>
      <button
        type="button"
        className="ghost"
        onClick={() => {
          setUseRecovery(!useRecovery);
          setValue('');
        }}
      >
        {useRecovery ? 'Usar el código de mi app' : 'Perdí mi teléfono: usar un código de recuperación'}
      </button>
    </form>
  );
}

/**
 * Solo en desarrollo (Vite dev o VITE_DEV_TOKEN_LOGIN=1): entrar con un token
 * emitido por la semilla de pruebas. El build de producción no lo incluye.
 */
function DevTokenLogin({ onToken }: { onToken: (t: string) => void }) {
  const [value, setValue] = useState('');
  if (!(import.meta.env.DEV || import.meta.env.VITE_DEV_TOKEN_LOGIN === '1')) return null;
  return (
    <details className="dev-login">
      <summary>Entrar con token de desarrollo</summary>
      <form
        className="login"
        onSubmit={(e) => {
          e.preventDefault();
          onToken(value.trim());
        }}
      >
        <label>
          Token
          <input type="password" autoComplete="off" value={value} onChange={(e) => setValue(e.target.value)} minLength={32} required />
        </label>
        <button type="submit">Entrar</button>
      </form>
    </details>
  );
}
