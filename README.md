# Proxmox Wake-on-LAN proxy
This tool lets you manage your Proxmox node, via Wake-on-LAN and the Proxmox API, based on the number of incoming requests.

## Usage
This is meant to be put after a reverse proxy but in front of the services running on your Proxmox node.
*If you do not put a reverse proxy in front of this service, attackers will be able to execute arbitrary HTTP requests using your hardware*.

To run the service without a reverse proxy in front, set `direct-mode = true` in `[manager]`.
In that mode the `X-Proxy-URL` and `X-Proxy-Target` headers are ignored,
requests are always handled by the single configured target (using its `default-url`),
and exactly one `[[targets]]` entry is required at startup.
This removes the need for a reverse proxy to inject those headers. It does not add authentication,
so still bind to loopback or a trusted network — or enable bearer token authentication below.

### Example setup
WAN ↔ Nginx (on the proxy host) ↔ Proxmox Wake-on-LAN proxy (on the proxy host) ↔ Proxmox node (on a separate host)

## Authentication
Set `method = "static-token"` in the `[authentication]` section and `hash` in `[authentication.static-token]` to require every incoming request to carry a
`Proxy-Authorization: Bearer <token>` header. When `method` is not set, no authentication is applied.
When `method = "static-token"` is set, the `[authentication.static-token]` section (and its required `hash` field) must be present. Requests without a matching token are
rejected with `407 Proxy Authentication Required` (with a `Proxy-Authenticate: Bearer` header).
The stored value must be a SHA-256 hash of the token — never the raw token —
as a 64-character lowercase hex string. The hash is validated at startup; a
malformed one is a fatal configuration error. Generate one e.g. with:

```sh
printf '%s' <token> | sha256sum
```

When unset, authentication is disabled. You can also supply the hash via the
`PWP_AUTHENTICATION__STATIC_TOKEN__HASH` environment variable instead of writing it into `pwp.toml`.

## Configuration
The application reads its configuration from `pwp.toml` in its working directory.
The repository ships two templates — copy the one you need to `pwp.toml` and replace
the placeholder values (MAC address, IP addresses, API token, VM IDs):

```sh
cp pwp.minimal.toml pwp.toml   # required fields only; everything else uses built-in defaults
# or
cp pwp.full.toml pwp.toml      # every option, fully documented, with defaults shown
```

`pwp.toml` is git-ignored because it will contain your real secrets.

## QEMU guest agent

The QEMU guest agent is required for this service to work.
It is the only way the proxy can check whether a VM is actually UP (via the `agent/ping` endpoint),
so without it the service cannot determine whether an application inside the VM has finished starting.

By default, the guest agent starts before your applications,
which can make the agent report the VM as running before the application is actually ready.
To defer the agent until after your applications are started, create a systemd drop-in:

```sh
sudo systemctl edit qemu-guest-agent.service
```

This creates `/etc/systemd/system/qemu-guest-agent.service.d/override.conf`.
Set it to make the guest agent start after your applications (adjust the service names to your setup):

```ini
[Unit]
After=docker.service
After=nginx.service
```

Then reload systemd and restart the agent so the ordering takes effect:

```sh
sudo systemctl daemon-reload
sudo systemctl restart qemu-guest-agent
```

## Enabling WoL on Proxmox

To enable Wake-on-LAN on a Proxmox host, you must configure the network interface to enable WoL.
Add the following to `/etc/network/interfaces` (replace `nic0` with your actual interface name):

```
iface nic0 inet manual
        post-up /usr/sbin/ethtool -s nic0 wol g
```

## Docker
Build and run with Docker Compose:
```sh
docker compose up -d
```
The container uses the host network stack (`network_mode: host`),
because Wake-on-LAN broadcasts must reach your LAN's broadcast domain;
bridge networking would confine them to the container's isolated network.
Your `pwp.toml` (copied from `pwp.minimal.toml` or `pwp.full.toml` first — see [Configuration](#configuration))
is mounted from the project directory into the container at `/app/pwp.toml` — make sure any paths
inside it (e.g. TLS certificate locations) exist within the container.

To build and run the image manually:
```sh
docker build -t proxmox-wol-proxy .
docker run -d --name proxmox-wol-proxy \
    --network host \
    --restart unless-stopped \
    -v "$(pwd)/pwp.toml:/app/pwp.toml:ro" \
    proxmox-wol-proxy
```

## License
This software is licensed under the [MIT](./LICENSE.md) license.
