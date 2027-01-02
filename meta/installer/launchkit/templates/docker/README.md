# Deploy __SLUG__ with Docker

Use a Linux Docker host (x86-64 or ARM64), or Docker Desktop in Linux container mode.
Use Docker Engine 28 or later and Compose 2.20.2 or later. Extract the ZIP in
a fresh private directory on the Docker host with POSIX file permissions.
Review the agents, granted tools, endpoints
and ports in `team/` and `compose.yaml`. Check the extracted files with
`sha256sum -c SHA256SUMS` on Linux.

```sh
sh deploy.sh
```

The script stages the deployment and configuration under `.forge-inputs/`,
accessible only to your account on the host. The container reads those copies
through read-only mounts. Keep the directory in place for restarts. To update
the team, use a fresh export. Original file permissions stay unchanged.

The first deploy builds the shared image if needed, asks privately for the
settings, checks the configuration, then waits for each planned identity
to be ready. It does not send a test message to a model.
Open [the Console](http://127.0.0.1:__PORT__/console/) as **forge-operator**.
For a remote host forward its loopback port over SSH on the same port.
Keep this team and the Docker daemon on a trusted host. An agent can make
billable model calls or contact services once running.

## Prepare once, reuse across teams

```sh
sh deploy.sh --prepare
docker image save __IMAGE__ -o colony-image.tar
```

Copy the image to a trusted Docker daemon of the same architecture with
`docker image load -i colony-image.tar`. Only `runtime/` goes into a build.
Check the source and the image with the person providing them. The local
image tag identifies the runtime recipe. It does not authenticate a publisher.
At first build the host downloads a Python base, dependencies and the verified
Meta SDK and native gateways. The colony setup and start use the prepared image.

For unattended setup, use `settings.example.json` as the list of fields. Pipe
a JSON object from your secret manager into `sh deploy.sh --stdin`. Keep real
values out of the package, environment of Compose and command line.

## Operate and upgrade

`docker compose ps` shows health. `docker compose logs --tail=50 colony` shows
startup. `docker compose stop` stops the process. Use `sh deploy.sh --start`
to resume it with saved settings. To change credentials, stop it and run
`sh deploy.sh` again. Use `docker compose down` when replacing the container.
Keep its named volumes for state (including private settings), data and workspace.
Never add `-v` when you want to retain state.

The project is `forge-__SLUG__`. Give a separate installation a different
`COMPOSE_PROJECT_NAME` and an unused Console port. Keep the same project name for
the same installation. Independent colonies need distinct names even in
different directories on the same host.

For a forward Meta patch upgrade, keep the original export and image. Review
the new export for the same team and prepare it with `sh deploy.sh --prepare`.
Run `docker compose down` in the old directory. From the new directory run
`sh deploy.sh --upgrade`. The command uses the existing private settings,
backs up the stopped volumes to a separate private Docker volume, and asks
Meta to check storage. Record the recovery volume name. A schema migration
or changed credentials need separate handling. If startup fails, inspect
the logs before retrying. Use `--start` if the version already advanced.

To restore a completed backup, stop the new team. From the original export
choose an unused Compose project name so the recovery uses empty volumes.
Replace the example volume ID with the recorded name and check it exists.

```sh
export COMPOSE_PROJECT_NAME=forge-__SLUG__-restored
backup=RECORDED_VOLUME_ID
docker volume inspect "$backup" >/dev/null &&
  sh deploy.sh --prepare &&
  docker compose run --rm -T --entrypoint tar -v "$backup:/srv/colony/recovery:ro" colony -xf recovery/volumes.tar &&
  sh deploy.sh --start
```

Check the restored roster and continue to use that project name. Keep backups
private. They contain credentials and session state. Copy them off the host
according to your recovery policy. Never attach an older runtime to upgraded
volumes.

This package contains the compiled agent team. It does not include separately
authored application callbacks, managed host credentials or local MCP programs.
A URL in the plan must be reachable from the container. Re-import
`team/blueprint.json` in Forge to edit the design.
