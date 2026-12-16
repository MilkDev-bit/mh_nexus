-- no-transaction
-- =====================================================================
-- MH Nexus · 011_messaging.sql
-- Mensajería interna por razón social: conversaciones de obra, de grupo
-- y directas. Solo los integrantes leen y escriben. Los mensajes no se
-- editan; el autor puede retirarlos (queda constancia de que existió).
-- =====================================================================
BEGIN;
SET LOCAL ROLE mh_owner;
SET LOCAL search_path = mh, pg_catalog;

CREATE TABLE mh.conversations (
  company_id  uuid NOT NULL REFERENCES mh.companies(id),
  id          uuid NOT NULL DEFAULT gen_random_uuid(),
  kind        text NOT NULL CHECK (kind IN ('project', 'group', 'direct')),
  project_id  uuid,
  title       text CHECK (length(btrim(title)) BETWEEN 1 AND 120),
  -- Para 'direct': "uuidMenor:uuidMayor". Evita dos chats directos entre las mismas personas.
  direct_key  text,
  created_by  uuid NOT NULL REFERENCES mh.users(id),
  created_at  timestamptz NOT NULL DEFAULT now(),
  last_message_at timestamptz,
  PRIMARY KEY (company_id, id),
  UNIQUE (id),
  FOREIGN KEY (company_id, project_id) REFERENCES mh.projects(company_id, id),
  CHECK ((kind = 'project') = (project_id IS NOT NULL)),
  CHECK ((kind = 'direct') = (direct_key IS NOT NULL)),
  CHECK (kind = 'direct' OR title IS NOT NULL),
  UNIQUE (company_id, direct_key)
);
CREATE UNIQUE INDEX conversations_one_per_project
  ON mh.conversations (company_id, project_id) WHERE kind = 'project';

CREATE TABLE mh.conversation_members (
  company_id      uuid NOT NULL REFERENCES mh.companies(id),
  conversation_id uuid NOT NULL,
  user_id         uuid NOT NULL REFERENCES mh.users(id),
  added_by        uuid,
  added_at        timestamptz NOT NULL DEFAULT now(),
  last_read_at    timestamptz,
  PRIMARY KEY (company_id, conversation_id, user_id),
  FOREIGN KEY (company_id, conversation_id) REFERENCES mh.conversations(company_id, id)
);
CREATE INDEX conversation_members_user_idx ON mh.conversation_members (company_id, user_id);

CREATE TABLE mh.messages (
  company_id      uuid NOT NULL REFERENCES mh.companies(id),
  id              uuid NOT NULL DEFAULT gen_random_uuid(),
  conversation_id uuid NOT NULL,
  author_id       uuid NOT NULL REFERENCES mh.users(id),
  body            text NOT NULL CHECK (length(btrim(body)) BETWEEN 1 AND 4000),
  -- Lo genera el cliente: reintentar el envío no duplica el mensaje.
  client_id       uuid NOT NULL,
  created_at      timestamptz NOT NULL DEFAULT now(),
  retracted_at    timestamptz,
  PRIMARY KEY (company_id, id),
  FOREIGN KEY (company_id, conversation_id) REFERENCES mh.conversations(company_id, id),
  UNIQUE (company_id, conversation_id, author_id, client_id)
);
CREATE INDEX messages_conversation_idx ON mh.messages (company_id, conversation_id, created_at DESC, id DESC);

-- ---------------------------------------------------------------------
-- Funciones auxiliares (SECURITY DEFINER para no recursar en las políticas)
-- ---------------------------------------------------------------------
CREATE FUNCTION mh.is_conversation_member(p_conversation uuid) RETURNS boolean
LANGUAGE sql STABLE SECURITY DEFINER
SET search_path = mh, pg_catalog AS $$
  SELECT EXISTS (
    SELECT 1 FROM mh.conversation_members m
    WHERE m.company_id = mh.current_company_id()
      AND m.conversation_id = p_conversation
      AND m.user_id = mh.current_user_id())
$$;

CREATE FUNCTION mh.conversation_created_by_me(p_conversation uuid) RETURNS boolean
LANGUAGE sql STABLE SECURITY DEFINER
SET search_path = mh, pg_catalog AS $$
  SELECT EXISTS (
    SELECT 1 FROM mh.conversations c
    WHERE c.company_id = mh.current_company_id()
      AND c.id = p_conversation
      AND c.created_by = mh.current_user_id())
$$;

-- Chat de una obra (si existe) y si el usuario actual puede entrar a él.
CREATE FUNCTION mh.project_conversation_id(p_project uuid) RETURNS uuid
LANGUAGE sql STABLE SECURITY DEFINER
SET search_path = mh, pg_catalog AS $$
  SELECT c.id FROM mh.conversations c
  WHERE c.company_id = mh.current_company_id() AND c.kind = 'project' AND c.project_id = p_project
$$;

CREATE FUNCTION mh.can_join_project_conversation(p_conversation uuid) RETURNS boolean
LANGUAGE sql STABLE SECURITY DEFINER
SET search_path = mh, pg_catalog AS $$
  SELECT EXISTS (
    SELECT 1 FROM mh.conversations c
    WHERE c.company_id = mh.current_company_id() AND c.id = p_conversation AND c.kind = 'project'
      AND (mh.is_company_admin() OR EXISTS (
            SELECT 1 FROM mh.project_members pm
            WHERE pm.company_id = c.company_id AND pm.project_id = c.project_id
              AND pm.user_id = mh.current_user_id())))
$$;

-- ¿Tiene el usuario una membresía vigente en la empresa activa?
CREATE FUNCTION mh.is_active_company_member(p_user uuid) RETURNS boolean
LANGUAGE sql STABLE SECURITY DEFINER
SET search_path = mh, pg_catalog AS $$
  SELECT EXISTS (
    SELECT 1 FROM mh.user_company_roles r
    WHERE r.company_id = mh.current_company_id()
      AND r.user_id = p_user AND r.revoked_at IS NULL)
$$;

-- Directorio de la empresa activa para cualquier integrante: solo id,
-- nombre y si sigue activo (sin correo ni roles). Incluye a quien ya salió,
-- para mostrar el autor de mensajes viejos.
CREATE FUNCTION mh.company_directory()
RETURNS TABLE (user_id uuid, display_name text, active boolean)
LANGUAGE sql STABLE SECURITY DEFINER
SET search_path = mh, pg_catalog AS $$
  SELECT u.id, u.display_name,
         bool_or(r.revoked_at IS NULL) AND u.active
  FROM mh.user_company_roles r JOIN mh.users u ON u.id = r.user_id
  WHERE r.company_id = mh.current_company_id()
    AND mh.is_active_company_member(mh.current_user_id())
  GROUP BY u.id, u.display_name, u.active
$$;

-- ---------------------------------------------------------------------
-- Reglas
-- ---------------------------------------------------------------------
CREATE FUNCTION mh.conversation_members_guard() RETURNS trigger
LANGUAGE plpgsql SET search_path = mh, pg_catalog AS $$
DECLARE c record;
BEGIN
  IF TG_OP = 'UPDATE' THEN
    -- Solo cada quien marca su propio "leído hasta"; nada más cambia.
    IF NEW.user_id <> mh.current_user_id()
       OR (NEW.company_id, NEW.conversation_id, NEW.user_id, NEW.added_by, NEW.added_at)
          IS DISTINCT FROM (OLD.company_id, OLD.conversation_id, OLD.user_id, OLD.added_by, OLD.added_at) THEN
      RAISE EXCEPTION 'solo puedes marcar como leída tu propia conversación' USING ERRCODE = '42501';
    END IF;
    RETURN NEW;
  END IF;
  IF TG_OP = 'DELETE' THEN
    -- Uno mismo sale de un grupo; un admin puede sacar a cualquiera.
    SELECT kind INTO c FROM mh.conversations
     WHERE company_id = OLD.company_id AND id = OLD.conversation_id;
    IF c.kind = 'direct' THEN
      RAISE EXCEPTION 'no se sale de una conversación directa' USING ERRCODE = 'MH422';
    END IF;
    IF OLD.user_id <> mh.current_user_id() AND NOT mh.is_company_admin() THEN
      RAISE EXCEPTION 'solo un admin saca a otra persona' USING ERRCODE = '42501';
    END IF;
    RETURN OLD;
  END IF;
  -- INSERT
  IF NOT mh.is_active_company_member(NEW.user_id) THEN
    RAISE EXCEPTION 'la persona no pertenece a esta razón social' USING ERRCODE = 'MH422';
  END IF;
  SELECT kind, project_id, direct_key INTO c FROM mh.conversations
   WHERE company_id = NEW.company_id AND id = NEW.conversation_id;
  IF c.kind = 'direct' AND strpos(c.direct_key, NEW.user_id::text) = 0 THEN
    RAISE EXCEPTION 'una conversación directa es solo entre dos personas' USING ERRCODE = 'MH422';
  END IF;
  -- Al chat de obra entran integrantes de la obra y administradores.
  IF c.kind = 'project' AND NOT EXISTS (
       SELECT 1 FROM mh.project_members pm
       WHERE pm.company_id = NEW.company_id AND pm.project_id = c.project_id
         AND pm.user_id = NEW.user_id)
     AND NOT EXISTS (
       SELECT 1 FROM mh.user_company_roles r
       WHERE r.company_id = NEW.company_id AND r.user_id = NEW.user_id
         AND r.role = 'admin' AND r.revoked_at IS NULL) THEN
    RAISE EXCEPTION 'en el chat de obra solo entran integrantes de la obra' USING ERRCODE = 'MH422';
  END IF;
  NEW.added_by := mh.current_user_id();
  NEW.added_at := now();
  NEW.last_read_at := NULL;
  RETURN NEW;
END $$;
CREATE TRIGGER conversation_members_guard
  BEFORE INSERT OR UPDATE OR DELETE ON mh.conversation_members
  FOR EACH ROW EXECUTE FUNCTION mh.conversation_members_guard();

CREATE FUNCTION mh.messages_guard() RETURNS trigger
LANGUAGE plpgsql SET search_path = mh, pg_catalog AS $$
BEGIN
  IF TG_OP = 'INSERT' THEN
    IF NEW.author_id <> mh.current_user_id() THEN
      RAISE EXCEPTION 'el autor es quien envía' USING ERRCODE = '42501';
    END IF;
    NEW.created_at := now();
    NEW.retracted_at := NULL;
    UPDATE mh.conversations SET last_message_at = NEW.created_at
     WHERE company_id = NEW.company_id AND id = NEW.conversation_id;
    RETURN NEW;
  END IF;
  -- UPDATE: solo retirar, solo el autor, una vez. El texto se borra.
  IF OLD.retracted_at IS NOT NULL OR NEW.retracted_at IS NULL
     OR OLD.author_id <> mh.current_user_id()
     OR (NEW.company_id, NEW.id, NEW.conversation_id, NEW.author_id, NEW.client_id, NEW.created_at)
        IS DISTINCT FROM (OLD.company_id, OLD.id, OLD.conversation_id, OLD.author_id, OLD.client_id, OLD.created_at) THEN
    RAISE EXCEPTION 'un mensaje solo lo retira su autor' USING ERRCODE = '42501';
  END IF;
  NEW.retracted_at := now();
  NEW.body := '(mensaje retirado)';
  RETURN NEW;
END $$;
CREATE TRIGGER messages_guard BEFORE INSERT OR UPDATE ON mh.messages
  FOR EACH ROW EXECUTE FUNCTION mh.messages_guard();

-- El dueño ejecuta el UPDATE de last_message_at desde el trigger del mensaje.
ALTER FUNCTION mh.messages_guard() SECURITY DEFINER;
-- El guard de integrantes debe ver la conversación aunque RLS aún la oculte al usuario.
ALTER FUNCTION mh.conversation_members_guard() SECURITY DEFINER;

-- Auditoría: altas de conversación, entradas/salidas de integrantes y retiros.
-- El contenido de los mensajes NO se copia a la bitácora.
CREATE FUNCTION mh.messaging_audit() RETURNS trigger
LANGUAGE plpgsql SET search_path = mh, pg_catalog AS $$
BEGIN
  IF TG_TABLE_NAME = 'conversations' THEN
    PERFORM mh.audit('conversation.created', 'conversation', NEW.id,
                     jsonb_build_object('kind', NEW.kind, 'project_id', NEW.project_id));
  ELSIF TG_TABLE_NAME = 'conversation_members' AND TG_OP = 'INSERT' THEN
    PERFORM mh.audit('conversation.member_added', 'conversation', NEW.conversation_id,
                     jsonb_build_object('user_id', NEW.user_id));
  ELSIF TG_TABLE_NAME = 'conversation_members' AND TG_OP = 'DELETE' THEN
    PERFORM mh.audit('conversation.member_removed', 'conversation', OLD.conversation_id,
                     jsonb_build_object('user_id', OLD.user_id));
    RETURN OLD;
  ELSIF TG_TABLE_NAME = 'messages' AND NEW.retracted_at IS NOT NULL AND OLD.retracted_at IS NULL THEN
    PERFORM mh.audit('message.retracted', 'message', NEW.id,
                     jsonb_build_object('conversation_id', NEW.conversation_id));
  END IF;
  RETURN NEW;
END $$;
CREATE TRIGGER conversations_audit AFTER INSERT ON mh.conversations
  FOR EACH ROW EXECUTE FUNCTION mh.messaging_audit();
CREATE TRIGGER conversation_members_audit AFTER INSERT OR DELETE ON mh.conversation_members
  FOR EACH ROW EXECUTE FUNCTION mh.messaging_audit();
CREATE TRIGGER messages_audit AFTER UPDATE ON mh.messages
  FOR EACH ROW EXECUTE FUNCTION mh.messaging_audit();

-- ---------------------------------------------------------------------
-- RLS
-- ---------------------------------------------------------------------
ALTER TABLE mh.conversations ENABLE ROW LEVEL SECURITY;
ALTER TABLE mh.conversations FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON mh.conversations
  USING (company_id = mh.current_company_id()) WITH CHECK (company_id = mh.current_company_id());
CREATE POLICY members_only ON mh.conversations AS RESTRICTIVE TO mh_app_rw
  USING (mh.is_conversation_member(id) OR created_by = mh.current_user_id())
  WITH CHECK (created_by = mh.current_user_id());

ALTER TABLE mh.conversation_members ENABLE ROW LEVEL SECURITY;
ALTER TABLE mh.conversation_members FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON mh.conversation_members
  USING (company_id = mh.current_company_id()) WITH CHECK (company_id = mh.current_company_id());
CREATE POLICY members_only ON mh.conversation_members AS RESTRICTIVE TO mh_app_rw
  USING (mh.is_conversation_member(conversation_id) OR mh.is_company_admin())
  WITH CHECK (mh.is_conversation_member(conversation_id)
              OR mh.conversation_created_by_me(conversation_id)
              OR (user_id = mh.current_user_id() AND mh.can_join_project_conversation(conversation_id)));

ALTER TABLE mh.messages ENABLE ROW LEVEL SECURITY;
ALTER TABLE mh.messages FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON mh.messages
  USING (company_id = mh.current_company_id()) WITH CHECK (company_id = mh.current_company_id());
CREATE POLICY members_only ON mh.messages AS RESTRICTIVE TO mh_app_rw
  USING (mh.is_conversation_member(conversation_id))
  WITH CHECK (mh.is_conversation_member(conversation_id));

REVOKE ALL ON mh.conversations, mh.conversation_members, mh.messages FROM PUBLIC;

DO $$
DECLARE bad text;
BEGIN
  SELECT string_agg(c.relname, ', ') INTO bad
  FROM pg_class c
  JOIN pg_namespace n ON n.oid = c.relnamespace
  JOIN pg_attribute a ON a.attrelid = c.oid AND a.attname = 'company_id' AND NOT a.attisdropped
  WHERE n.nspname = 'mh' AND c.relkind = 'r'
    AND (NOT c.relrowsecurity OR NOT c.relforcerowsecurity
         OR NOT EXISTS (SELECT 1 FROM pg_policy p WHERE p.polrelid = c.oid));
  IF bad IS NOT NULL THEN
    RAISE EXCEPTION 'Tablas sin RLS forzada: %', bad;
  END IF;
END $$;

-- ---------------------------------------------------------------------
-- Permisos
-- ---------------------------------------------------------------------
REVOKE EXECUTE ON FUNCTION mh.is_conversation_member(uuid), mh.conversation_created_by_me(uuid),
  mh.is_active_company_member(uuid), mh.project_conversation_id(uuid),
  mh.can_join_project_conversation(uuid), mh.conversation_members_guard(), mh.messages_guard(),
  mh.messaging_audit(), mh.company_directory()
  FROM PUBLIC;
GRANT EXECUTE ON FUNCTION mh.is_conversation_member(uuid), mh.conversation_created_by_me(uuid),
  mh.is_active_company_member(uuid), mh.company_directory(), mh.project_conversation_id(uuid),
  mh.can_join_project_conversation(uuid)
  TO mh_app_rw;

GRANT SELECT, INSERT ON mh.conversations TO mh_app_rw;
GRANT SELECT, INSERT, DELETE ON mh.conversation_members TO mh_app_rw;
GRANT UPDATE (last_read_at) ON mh.conversation_members TO mh_app_rw;
GRANT SELECT, INSERT ON mh.messages TO mh_app_rw;
GRANT UPDATE (retracted_at, body) ON mh.messages TO mh_app_rw;

COMMIT;
