-- The world server's admin gRPC port for each realm, so the admin client knows where to reach the
-- world-server control plane (WorldAdminService). The realm `address`/`port` are the *game* endpoint
-- the client connects to; the gRPC admin endpoint is separate. Defaults to the conventional 50052.
ALTER TABLE realm.list ADD COLUMN grpc_port integer NOT NULL DEFAULT 50052;
