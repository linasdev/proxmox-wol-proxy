# Proxmox Wake-on-LAN proxy
This tool lets you manage your Proxmox node, via Wake-on-LAN and the Proxmox API, based on the number of incoming requests.

## Usage
This is meant to be put after a reverse proxy but in front of the services running on your Proxmox node.
*If you do not put a reverse proxy in front of this service, attackers will be able to execute arbitrary HTTP requests using your hardware*.

### Example setup
WAN ↔ Nginx (on the proxy host) ↔ Proxmox Wake-on-LAN proxy (on the proxy host) ↔ Proxmox node (on a separate host)

## Docker
Build and run with Docker Compose:
```sh
docker compose up -d --build
```
The container uses the host network stack (`network_mode: host`), because Wake-on-LAN broadcasts must reach your LAN's broadcast domain; bridge networking would confine them to the container's isolated network. Your `pwp.toml` is mounted from the project directory into the container at `/app/pwp.toml` — make sure any paths inside it (e.g. TLS certificate locations) exist within the container.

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
