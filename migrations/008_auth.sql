-- no-transaction
-- =====================================================================
-- MH Nexus · 008_auth.sql
-- Inicio de sesión real: contraseña (Argon2id), segundo factor TOTP
-- obligatorio, códigos de recuperación, bloqueo por intentos y alta de
-- usuarios por el administrador de la razón social activa.
--
-- Reglas que la base de datos garantiza aunque la API falle:
--   * El rol de aplicación NO puede leer ni escribir las tablas de
--     credenciales: no tiene permisos sobre ellas y tienen RLS sin
--     políticas. Todo pasa por funciones SECURITY DEFINER acotadas.
--   * Un código TOTP no se acepta dos veces (paso de tiempo monotónico).
--   * Un reto de inicio de sesión expira en 10 minutos y admite 5 intentos.
--   * Solo un administrador vigente de la empresa activa puede otorgar o
--     revocar membresías en ESA empresa, y nunca su propio rol admin.
--   * Un administrador NO puede cambiar la contraseña ni el MFA de una
--     cuenta que ya existe (podría pertenecer a otra razón social).
--
-- Fuentes: OWASP Password Storage Cheat Sheet (Argon2id m=19 MiB, t=2,
-- p=1), NIST SP 800-63B-4 (longitud, lista de bloqueo, sin reglas de
-- composición, límite de intentos), RFC 6238 (TOTP, ±1 paso).
-- =====================================================================
BEGIN;
SET LOCAL ROLE mh_owner;
SET LOCAL search_path = mh, pg_catalog;

-- ---------------------------------------------------------------------
-- Credenciales (global, sin company_id: la identidad es del grupo)
-- ---------------------------------------------------------------------
CREATE TABLE mh.user_credentials (
  user_id               uuid PRIMARY KEY REFERENCES mh.users(id),
  -- Cadena PHC: $argon2id$v=19$m=...,t=...,p=...$sal$hash
  password_hash         text NOT NULL CHECK (password_hash LIKE '$argon2id$%'),
  password_changed_at   timestamptz NOT NULL DEFAULT now(),
  must_change_password  boolean NOT NULL DEFAULT true,
  failed_attempts       integer NOT NULL DEFAULT 0 CHECK (failed_attempts >= 0),
  locked_until          timestamptz,
  -- Secreto TOTP cifrado con AES-256-GCM (llave fuera de la base).
  mfa_nonce             bytea CHECK (mfa_nonce IS NULL OR octet_length(mfa_nonce) = 12),
  mfa_secret_ct         bytea,
  mfa_confirmed_at      timestamptz,
  -- Último paso TOTP aceptado: impide reutilizar un código.
  mfa_last_step         bigint NOT NULL DEFAULT 0,
  CHECK ((mfa_nonce IS NULL) = (mfa_secret_ct IS NULL)),
  CHECK (mfa_confirmed_at IS NULL OR mfa_secret_ct IS NOT NULL)
);

CREATE TABLE mh.mfa_recovery_codes (
  user_id    uuid NOT NULL REFERENCES mh.users(id),
  code_hash  bytea NOT NULL CHECK (octet_length(code_hash) = 32),
  created_at timestamptz NOT NULL DEFAULT now(),
  used_at    timestamptz,
  PRIMARY KEY (user_id, code_hash)
);

-- Reto entre pasos del inicio de sesión. Solo se guarda SHA-256 del token.
CREATE TABLE mh.login_challenges (
  token_hash  bytea PRIMARY KEY CHECK (octet_length(token_hash) = 32),
  user_id     uuid NOT NULL REFERENCES mh.users(id),
  stage       text NOT NULL CHECK (stage IN ('change_password', 'enroll', 'mfa')),
  attempts    integer NOT NULL DEFAULT 0,
  created_at  timestamptz NOT NULL DEFAULT now(),
  expires_at  timestamptz NOT NULL DEFAULT now() + interval '10 minutes',
  consumed_at timestamptz
);
CREATE INDEX login_challenges_user_idx ON mh.login_challenges (user_id);

-- Bitácora de autenticación (global, inmutable). No guarda contraseñas,
-- códigos ni tokens.
CREATE TABLE mh.auth_events (
  id         bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  user_id    uuid REFERENCES mh.users(id),
  event      text NOT NULL CHECK (event IN (
               'password_ok', 'password_failed', 'locked', 'password_changed',
               'mfa_enrolled', 'mfa_ok', 'mfa_failed', 'recovery_code_used',
               'session_created', 'logout', 'user_created')),
  at         timestamptz NOT NULL DEFAULT now()
);
CREATE TRIGGER auth_events_immutable BEFORE UPDATE OR DELETE ON mh.auth_events
  FOR EACH ROW EXECUTE FUNCTION mh.audit_log_immutable();

-- RLS sin políticas: el rol de aplicación no ve ninguna fila aunque
-- alguien le otorgue SELECT por error. El dueño (funciones de abajo) sí.
ALTER TABLE mh.user_credentials   ENABLE ROW LEVEL SECURITY;
ALTER TABLE mh.mfa_recovery_codes ENABLE ROW LEVEL SECURITY;
ALTER TABLE mh.login_challenges   ENABLE ROW LEVEL SECURITY;
ALTER TABLE mh.auth_events        ENABLE ROW LEVEL SECURITY;
REVOKE ALL ON mh.user_credentials, mh.mfa_recovery_codes, mh.login_challenges, mh.auth_events
  FROM PUBLIC;

-- Política de bloqueo: cada 5 fallos consecutivos (contraseña o segundo
-- factor) la cuenta queda bloqueada 15 minutos. Un inicio completo exitoso
-- reinicia el contador. NIST pide como máximo 100 fallos consecutivos; aquí
-- el límite efectivo es mucho menor.
CREATE FUNCTION mh.auth_register_failure(p_user uuid, p_event text)
RETURNS void LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = mh, pg_catalog AS $$
DECLARE n integer;
BEGIN
  UPDATE mh.user_credentials
     SET failed_attempts = failed_attempts + 1
   WHERE user_id = p_user
  RETURNING failed_attempts INTO n;
  INSERT INTO mh.auth_events (user_id, event) VALUES (p_user, p_event);
  IF n IS NOT NULL AND n % 5 = 0 THEN
    UPDATE mh.user_credentials SET locked_until = now() + interval '15 minutes'
     WHERE user_id = p_user;
    INSERT INTO mh.auth_events (user_id, event) VALUES (p_user, 'locked');
  END IF;
END $$;

-- ---------------------------------------------------------------------
-- Paso 1: contraseña
-- ---------------------------------------------------------------------
-- Devuelve el hash para verificarlo en la API (Postgres no trae Argon2).
-- Sin fila si el correo no existe, la cuenta está inactiva o no tiene
-- credencial. `locked` indica bloqueo vigente.
CREATE FUNCTION mh.auth_lookup(p_email text)
RETURNS TABLE (user_id uuid, password_hash text, locked boolean,
               must_change_password boolean, mfa_enabled boolean)
LANGUAGE sql STABLE SECURITY DEFINER
SET search_path = mh, pg_catalog AS $$
  SELECT u.id, c.password_hash,
         coalesce(c.locked_until > now(), false),
         c.must_change_password,
         c.mfa_confirmed_at IS NOT NULL
  FROM mh.users u JOIN mh.user_credentials c ON c.user_id = u.id
  WHERE u.email = lower(trim(p_email)) AND u.active
$$;

CREATE FUNCTION mh.auth_password_failed(p_user uuid)
RETURNS void LANGUAGE sql VOLATILE SECURITY DEFINER
SET search_path = mh, pg_catalog AS $$
  SELECT mh.auth_register_failure(p_user, 'password_failed')
$$;

-- Contraseña correcta: abre un reto en la etapa que toque.
CREATE FUNCTION mh.auth_password_ok(p_user uuid, p_challenge bytea, p_stage text)
RETURNS void LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = mh, pg_catalog AS $$
BEGIN
  -- Un reto vivo por usuario: los anteriores dejan de servir.
  UPDATE mh.login_challenges SET consumed_at = now()
   WHERE user_id = p_user AND consumed_at IS NULL;
  INSERT INTO mh.login_challenges (token_hash, user_id, stage)
  VALUES (p_challenge, p_user, p_stage);
  INSERT INTO mh.auth_events (user_id, event) VALUES (p_user, 'password_ok');
END $$;

-- ---------------------------------------------------------------------
-- Retos
-- ---------------------------------------------------------------------
-- Toma el reto vigente con bloqueo de fila (dos peticiones con el mismo
-- reto se serializan). Devuelve también el secreto TOTP cifrado.
CREATE FUNCTION mh.auth_challenge(p_challenge bytea)
RETURNS TABLE (user_id uuid, email text, display_name text, stage text, password_hash text,
               mfa_nonce bytea, mfa_secret_ct bytea, mfa_last_step bigint, mfa_enabled boolean)
LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = mh, pg_catalog AS $$
DECLARE r mh.login_challenges;
BEGIN
  SELECT * INTO r FROM mh.login_challenges
   WHERE token_hash = p_challenge
     AND consumed_at IS NULL AND expires_at > now() AND attempts < 5
   FOR UPDATE;
  IF NOT FOUND THEN RETURN; END IF;
  -- Cuenta desactivada o bloqueada a mitad del flujo: el reto no sirve.
  IF NOT EXISTS (SELECT 1 FROM mh.users u JOIN mh.user_credentials c ON c.user_id = u.id
                  WHERE u.id = r.user_id AND u.active
                    AND (c.locked_until IS NULL OR c.locked_until <= now())) THEN
    RETURN;
  END IF;
  RETURN QUERY
    SELECT r.user_id, u.email, u.display_name, r.stage, c.password_hash, c.mfa_nonce, c.mfa_secret_ct,
           c.mfa_last_step, c.mfa_confirmed_at IS NOT NULL
    FROM mh.user_credentials c JOIN mh.users u ON u.id = c.user_id
    WHERE c.user_id = r.user_id;
END $$;

CREATE FUNCTION mh.auth_challenge_failed(p_challenge bytea, p_event text)
RETURNS void LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = mh, pg_catalog AS $$
DECLARE u uuid;
BEGIN
  IF p_event NOT IN ('mfa_failed', 'password_failed') THEN
    RAISE EXCEPTION 'evento inválido' USING ERRCODE = 'MH422';
  END IF;
  UPDATE mh.login_challenges SET attempts = attempts + 1
   WHERE token_hash = p_challenge AND consumed_at IS NULL
  RETURNING user_id INTO u;
  IF u IS NOT NULL THEN
    PERFORM mh.auth_register_failure(u, p_event);
  END IF;
END $$;

CREATE FUNCTION mh.auth_challenge_advance(p_challenge bytea, p_from text, p_to text)
RETURNS boolean LANGUAGE sql VOLATILE SECURITY DEFINER
SET search_path = mh, pg_catalog AS $$
  WITH r AS (
    UPDATE mh.login_challenges SET stage = p_to, attempts = 0
     WHERE token_hash = p_challenge AND stage = p_from
       AND consumed_at IS NULL AND expires_at > now()
    RETURNING 1)
  SELECT EXISTS (SELECT 1 FROM r)
$$;

-- ---------------------------------------------------------------------
-- Cambio de contraseña obligatorio (contraseña temporal del admin)
-- ---------------------------------------------------------------------
CREATE FUNCTION mh.auth_change_password(p_challenge bytea, p_hash text, p_next_stage text)
RETURNS boolean LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = mh, pg_catalog AS $$
DECLARE u uuid;
BEGIN
  IF p_next_stage NOT IN ('enroll', 'mfa') THEN
    RAISE EXCEPTION 'etapa inválida' USING ERRCODE = 'MH422';
  END IF;
  UPDATE mh.login_challenges SET stage = p_next_stage, attempts = 0
   WHERE token_hash = p_challenge AND stage = 'change_password'
     AND consumed_at IS NULL AND expires_at > now()
  RETURNING user_id INTO u;
  IF u IS NULL THEN RETURN false; END IF;
  UPDATE mh.user_credentials
     SET password_hash = p_hash, must_change_password = false, password_changed_at = now()
   WHERE user_id = u;
  -- Cambiar contraseña cierra cualquier sesión abierta de la cuenta.
  UPDATE mh.sessions SET revoked_at = now() WHERE user_id = u AND revoked_at IS NULL;
  INSERT INTO mh.auth_events (user_id, event) VALUES (u, 'password_changed');
  RETURN true;
END $$;

-- ---------------------------------------------------------------------
-- Alta del segundo factor (TOTP)
-- ---------------------------------------------------------------------
-- Guarda un secreto pendiente (aún no confirmado). Solo en etapa 'enroll'
-- y solo si la cuenta no tiene MFA confirmado.
CREATE FUNCTION mh.auth_mfa_set_pending(p_challenge bytea, p_nonce bytea, p_ct bytea)
RETURNS boolean LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = mh, pg_catalog AS $$
DECLARE u uuid;
BEGIN
  SELECT user_id INTO u FROM mh.login_challenges
   WHERE token_hash = p_challenge AND stage = 'enroll'
     AND consumed_at IS NULL AND expires_at > now() AND attempts < 5;
  IF u IS NULL THEN RETURN false; END IF;
  UPDATE mh.user_credentials
     SET mfa_nonce = p_nonce, mfa_secret_ct = p_ct, mfa_last_step = 0
   WHERE user_id = u AND mfa_confirmed_at IS NULL;
  RETURN FOUND;
END $$;

-- ---------------------------------------------------------------------
-- Cierre del flujo: código válido → sesión
-- ---------------------------------------------------------------------
-- p_step: paso TOTP aceptado (NULL si se usó código de recuperación).
-- p_recovery: SHA-256 del código de recuperación usado (o NULL).
-- p_new_codes: en el alta, los hashes de los códigos de recuperación.
-- Devuelve el usuario, o NULL si el paso ya se usó o el código no existe.
CREATE FUNCTION mh.auth_finish(p_challenge bytea, p_step bigint, p_recovery bytea,
                               p_new_codes bytea[], p_session bytea, p_ttl interval)
RETURNS uuid LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = mh, pg_catalog AS $$
DECLARE r mh.login_challenges;
BEGIN
  IF p_ttl > interval '24 hours' OR p_ttl < interval '5 minutes' THEN
    RAISE EXCEPTION 'duración de sesión fuera de rango' USING ERRCODE = 'MH422';
  END IF;
  SELECT * INTO r FROM mh.login_challenges
   WHERE token_hash = p_challenge AND stage IN ('enroll', 'mfa')
     AND consumed_at IS NULL AND expires_at > now() AND attempts < 5
   FOR UPDATE;
  IF NOT FOUND THEN RETURN NULL; END IF;

  IF p_step IS NOT NULL THEN
    -- Anti-reuso: el paso debe ser estrictamente mayor que el último.
    UPDATE mh.user_credentials SET mfa_last_step = p_step
     WHERE user_id = r.user_id AND mfa_last_step < p_step AND mfa_secret_ct IS NOT NULL;
    IF NOT FOUND THEN RETURN NULL; END IF;
  ELSIF p_recovery IS NOT NULL AND r.stage = 'mfa' THEN
    UPDATE mh.mfa_recovery_codes SET used_at = now()
     WHERE user_id = r.user_id AND code_hash = p_recovery AND used_at IS NULL;
    IF NOT FOUND THEN RETURN NULL; END IF;
    INSERT INTO mh.auth_events (user_id, event) VALUES (r.user_id, 'recovery_code_used');
  ELSE
    RETURN NULL;
  END IF;

  IF r.stage = 'enroll' THEN
    IF coalesce(array_length(p_new_codes, 1), 0) < 8 THEN
      RAISE EXCEPTION 'faltan códigos de recuperación' USING ERRCODE = 'MH422';
    END IF;
    UPDATE mh.user_credentials SET mfa_confirmed_at = now()
     WHERE user_id = r.user_id AND mfa_confirmed_at IS NULL;
    IF NOT FOUND THEN RETURN NULL; END IF;
    UPDATE mh.users SET mfa_enrolled = true WHERE id = r.user_id;
    DELETE FROM mh.mfa_recovery_codes WHERE user_id = r.user_id;
    INSERT INTO mh.mfa_recovery_codes (user_id, code_hash)
      SELECT r.user_id, h FROM unnest(p_new_codes) AS h;
    INSERT INTO mh.auth_events (user_id, event) VALUES (r.user_id, 'mfa_enrolled');
  ELSE
    INSERT INTO mh.auth_events (user_id, event)
      VALUES (r.user_id, CASE WHEN p_step IS NULL THEN 'recovery_code_used' ELSE 'mfa_ok' END);
  END IF;

  UPDATE mh.login_challenges SET consumed_at = now() WHERE token_hash = p_challenge;
  UPDATE mh.user_credentials SET failed_attempts = 0, locked_until = NULL
   WHERE user_id = r.user_id;
  INSERT INTO mh.sessions (token_hash, user_id, expires_at, mfa_at)
  VALUES (p_session, r.user_id, now() + p_ttl, now());
  INSERT INTO mh.auth_events (user_id, event) VALUES (r.user_id, 'session_created');
  RETURN r.user_id;
END $$;

CREATE FUNCTION mh.auth_logout(p_session bytea)
RETURNS boolean LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = mh, pg_catalog AS $$
DECLARE u uuid;
BEGIN
  UPDATE mh.sessions SET revoked_at = now()
   WHERE token_hash = p_session AND revoked_at IS NULL
  RETURNING user_id INTO u;
  IF u IS NULL THEN RETURN false; END IF;
  INSERT INTO mh.auth_events (user_id, event) VALUES (u, 'logout');
  RETURN true;
END $$;

CREATE FUNCTION mh.auth_remaining_recovery_codes()
RETURNS integer LANGUAGE sql STABLE SECURITY DEFINER
SET search_path = mh, pg_catalog AS $$
  SELECT count(*)::integer FROM mh.mfa_recovery_codes
   WHERE user_id = mh.current_user_id() AND used_at IS NULL
$$;

-- ---------------------------------------------------------------------
-- Administración de usuarios de la empresa activa
-- ---------------------------------------------------------------------
CREATE FUNCTION mh.is_company_admin() RETURNS boolean
LANGUAGE sql STABLE SECURITY DEFINER
SET search_path = mh, pg_catalog AS $$
  SELECT EXISTS (
    SELECT 1 FROM mh.user_company_roles r
     WHERE r.company_id = mh.current_company_id()
       AND r.user_id = mh.current_user_id()
       AND r.role = 'admin' AND r.revoked_at IS NULL)
$$;

-- Defensa en profundidad: aunque RLS limita las membresías a la empresa
-- activa, solo su administrador puede crearlas o cambiarlas, y no puede
-- tocar su propio rol admin (evita dejar la empresa sin administrador por
-- error). Cargas sin usuario en contexto (migraciones, semillas) pasan.
CREATE FUNCTION mh.user_company_roles_guard() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
  IF mh.current_user_id() IS NULL THEN RETURN NEW; END IF;
  IF NOT mh.is_company_admin() OR NEW.company_id IS DISTINCT FROM mh.current_company_id() THEN
    RAISE EXCEPTION 'solo un administrador de la empresa gestiona membresías'
      USING ERRCODE = '42501';
  END IF;
  IF TG_OP = 'UPDATE' THEN
    IF NEW.user_id <> OLD.user_id OR NEW.role <> OLD.role OR NEW.company_id <> OLD.company_id THEN
      RAISE EXCEPTION 'membresía inmutable salvo permisos y revocación' USING ERRCODE = 'MH422';
    END IF;
    IF OLD.user_id = mh.current_user_id() AND OLD.role = 'admin' AND NEW.revoked_at IS NOT NULL THEN
      RAISE EXCEPTION 'no puedes revocar tu propio rol de administrador' USING ERRCODE = 'MH409';
    END IF;
  END IF;
  PERFORM mh.audit(lower(TG_OP), 'user_company_role', NEW.id,
                   jsonb_build_object('user_id', NEW.user_id, 'role', NEW.role,
                                      'permissions', NEW.permissions,
                                      'revoked', NEW.revoked_at IS NOT NULL));
  RETURN NEW;
END $$;
CREATE TRIGGER user_company_roles_guard BEFORE INSERT OR UPDATE ON mh.user_company_roles
  FOR EACH ROW EXECUTE FUNCTION mh.user_company_roles_guard();

-- Alta por el admin de la empresa activa. Si el correo ya existe (la
-- persona trabaja en otra razón social) NO se toca su contraseña ni su MFA:
-- solo se le agrega la membresía. Devuelve (user_id, created).
CREATE FUNCTION mh.admin_create_user(p_email text, p_display_name text, p_password_hash text)
RETURNS TABLE (user_id uuid, created boolean)
LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = mh, pg_catalog AS $$
DECLARE u uuid; e text := lower(trim(p_email));
BEGIN
  IF NOT mh.is_company_admin() THEN
    RAISE EXCEPTION 'solo un administrador de la empresa da de alta usuarios'
      USING ERRCODE = '42501';
  END IF;
  IF e !~ '^[^@\s]+@[^@\s]+\.[^@\s]+$' OR length(e) > 254 THEN
    RAISE EXCEPTION 'correo inválido' USING ERRCODE = 'MH422';
  END IF;
  IF length(trim(p_display_name)) NOT BETWEEN 2 AND 120 THEN
    RAISE EXCEPTION 'nombre inválido' USING ERRCODE = 'MH422';
  END IF;
  SELECT id INTO u FROM mh.users WHERE email = e;
  IF FOUND THEN
    user_id := u; created := false; RETURN NEXT; RETURN;
  END IF;
  INSERT INTO mh.users (email, display_name, mfa_enrolled)
  VALUES (e, trim(p_display_name), false) RETURNING id INTO u;
  INSERT INTO mh.user_credentials (user_id, password_hash, must_change_password)
  VALUES (u, p_password_hash, true);
  INSERT INTO mh.auth_events (user_id, event) VALUES (u, 'user_created');
  PERFORM mh.audit('create', 'user', u, jsonb_build_object('email', e));
  user_id := u; created := true; RETURN NEXT;
END $$;

-- Miembros de la empresa activa (solo admin). Muestra correo y nombre de
-- quien tiene o tuvo membresía AQUÍ; nunca de otras empresas.
CREATE FUNCTION mh.company_members()
RETURNS TABLE (user_id uuid, email text, display_name text, active boolean,
               mfa_enrolled boolean, must_change_password boolean, locked boolean,
               roles text[], permissions text[])
LANGUAGE plpgsql STABLE SECURITY DEFINER
SET search_path = mh, pg_catalog AS $$
BEGIN
  IF NOT mh.is_company_admin() THEN
    RAISE EXCEPTION 'solo administradores' USING ERRCODE = '42501';
  END IF;
  RETURN QUERY
    SELECT u.id, u.email, u.display_name, u.active, u.mfa_enrolled,
           coalesce(c.must_change_password, false),
           coalesce(c.locked_until > now(), false),
           array_agg(r.role ORDER BY r.role) FILTER (WHERE r.revoked_at IS NULL),
           (SELECT array_agg(DISTINCT p ORDER BY p)
              FROM mh.user_company_roles r2, unnest(r2.permissions) p
             WHERE r2.company_id = mh.current_company_id() AND r2.user_id = u.id
               AND r2.revoked_at IS NULL)
    FROM mh.user_company_roles r
    JOIN mh.users u ON u.id = r.user_id
    LEFT JOIN mh.user_credentials c ON c.user_id = u.id
    WHERE r.company_id = mh.current_company_id()
    GROUP BY u.id, u.email, u.display_name, u.active, u.mfa_enrolled,
             c.must_change_password, c.locked_until
    ORDER BY u.display_name;
END $$;

-- Perfil propio (para la barra superior).
CREATE FUNCTION mh.my_profile()
RETURNS TABLE (user_id uuid, email text, display_name text, mfa_enrolled boolean)
LANGUAGE sql STABLE SECURITY DEFINER
SET search_path = mh, pg_catalog AS $$
  SELECT id, email, display_name, mfa_enrolled FROM mh.users WHERE id = mh.current_user_id()
$$;

-- Las funciones nuevas nacen ejecutables por PUBLIC: se retira y se otorga
-- solo lo necesario al rol de aplicación.
REVOKE EXECUTE ON FUNCTION
  mh.auth_register_failure(uuid, text),
  mh.auth_lookup(text), mh.auth_password_failed(uuid),
  mh.auth_password_ok(uuid, bytea, text), mh.auth_challenge(bytea),
  mh.auth_challenge_failed(bytea, text), mh.auth_challenge_advance(bytea, text, text),
  mh.auth_change_password(bytea, text, text), mh.auth_mfa_set_pending(bytea, bytea, bytea),
  mh.auth_finish(bytea, bigint, bytea, bytea[], bytea, interval), mh.auth_logout(bytea),
  mh.auth_remaining_recovery_codes(), mh.is_company_admin(), mh.user_company_roles_guard(),
  mh.admin_create_user(text, text, text), mh.company_members(), mh.my_profile()
  FROM PUBLIC;
GRANT EXECUTE ON FUNCTION
  mh.auth_lookup(text), mh.auth_password_failed(uuid),
  mh.auth_password_ok(uuid, bytea, text), mh.auth_challenge(bytea),
  mh.auth_challenge_failed(bytea, text), mh.auth_challenge_advance(bytea, text, text),
  mh.auth_change_password(bytea, text, text), mh.auth_mfa_set_pending(bytea, bytea, bytea),
  mh.auth_finish(bytea, bigint, bytea, bytea[], bytea, interval), mh.auth_logout(bytea),
  mh.auth_remaining_recovery_codes(), mh.is_company_admin(),
  mh.admin_create_user(text, text, text), mh.company_members(), mh.my_profile()
  TO mh_app_rw;

COMMIT;
