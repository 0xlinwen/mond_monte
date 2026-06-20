from __future__ import annotations

import argparse
from dataclasses import dataclass
import json
from pathlib import Path
import shlex
from typing import Any

JsonObject = dict[str, Any]
DEFAULT_USER = "algo"
DEFAULT_GROUP = "algo"
DEFAULT_ENV_FILE = "/etc/algo-mm/algo-mm.env"
DEFAULT_MARKET_DATA_ROOT = "/data/market_data"
DEFAULT_CATALOG_ROOT = "/data/algo-mm-catalog"
DEFAULT_SYNC_INTERVAL = "5min"
DEFAULT_AVRO_CODEC = "zstandard"
DEFAULT_DATA_PREFIX = "market-data/v1"
DEFAULT_CATALOG_PREFIX = "catalog/v1"


@dataclass(frozen=True)
class CaptureService:
    name: str
    binary: str
    config_env: str | None = None
    config_path: str | None = None
    extra_env: dict[str, str] | None = None

    @property
    def unit_name(self) -> str:
        return f"algo-mm-capture-{self.name}.service"


@dataclass(frozen=True)
class DeploymentConfig:
    repo_path: str
    user: str = DEFAULT_USER
    group: str = DEFAULT_GROUP
    env_file: str = DEFAULT_ENV_FILE
    market_data_root: str = DEFAULT_MARKET_DATA_ROOT
    catalog_root: str = DEFAULT_CATALOG_ROOT
    avro_codec: str = DEFAULT_AVRO_CODEC
    rclone_remote: str | None = None
    rclone_config_path: str | None = None
    data_prefix: str = DEFAULT_DATA_PREFIX
    catalog_prefix: str = DEFAULT_CATALOG_PREFIX
    sync_interval: str = DEFAULT_SYNC_INTERVAL
    python_bin: str = "python3"
    rclone_bin: str = "rclone"
    capture_services: tuple[CaptureService, ...] = ()

    @classmethod
    def from_file(cls, path: str | Path) -> "DeploymentConfig":
        with Path(path).open(encoding="utf-8") as handle:
            return cls.from_dict(json.load(handle))

    @classmethod
    def from_dict(cls, data: JsonObject) -> "DeploymentConfig":
        if not isinstance(data, dict):
            raise ValueError("deployment config must be a JSON object")
        repo_path = data.get("repo_path")
        if not isinstance(repo_path, str) or not repo_path:
            raise ValueError("repo_path is required")
        return cls(
            repo_path=repo_path,
            user=str(data.get("user", DEFAULT_USER)),
            group=str(data.get("group", DEFAULT_GROUP)),
            env_file=str(data.get("env_file", DEFAULT_ENV_FILE)),
            market_data_root=str(data.get("market_data_root", DEFAULT_MARKET_DATA_ROOT)),
            catalog_root=str(data.get("catalog_root", DEFAULT_CATALOG_ROOT)),
            avro_codec=str(data.get("avro_codec", DEFAULT_AVRO_CODEC)),
            rclone_remote=_optional_str(data.get("rclone_remote")),
            rclone_config_path=_optional_str(data.get("rclone_config_path")),
            data_prefix=str(data.get("data_prefix", DEFAULT_DATA_PREFIX)),
            catalog_prefix=str(data.get("catalog_prefix", DEFAULT_CATALOG_PREFIX)),
            sync_interval=str(data.get("sync_interval", DEFAULT_SYNC_INTERVAL)),
            python_bin=str(data.get("python_bin", "python3")),
            rclone_bin=str(data.get("rclone_bin", "rclone")),
            capture_services=tuple(
                _capture_service_from_dict(item)
                for item in data.get("capture_services", [])
            ),
        )


def generate_deployment(config: DeploymentConfig, output_dir: str | Path) -> list[Path]:
    output_dir = Path(output_dir)
    systemd_dir = output_dir / "systemd"
    bin_dir = output_dir / "bin"
    env_dir = output_dir / "etc"
    systemd_dir.mkdir(parents=True, exist_ok=True)
    bin_dir.mkdir(parents=True, exist_ok=True)
    env_dir.mkdir(parents=True, exist_ok=True)

    written: list[Path] = []
    for service in config.capture_services:
        path = systemd_dir / service.unit_name
        path.write_text(capture_unit(config, service), encoding="utf-8")
        written.append(path)

    upload_script = bin_dir / "algo-mm-catalog-upload.sh"
    upload_script.write_text(catalog_upload_script(config), encoding="utf-8")
    upload_script.chmod(0o755)
    written.append(upload_script)

    service_path = systemd_dir / "algo-mm-catalog-upload.service"
    service_path.write_text(catalog_upload_unit(config), encoding="utf-8")
    written.append(service_path)

    timer_path = systemd_dir / "algo-mm-catalog-upload.timer"
    timer_path.write_text(catalog_upload_timer(config), encoding="utf-8")
    written.append(timer_path)

    env_path = env_dir / "algo-mm.env.example"
    env_path.write_text(env_example(config), encoding="utf-8")
    written.append(env_path)

    readme_path = output_dir / "README.md"
    readme_path.write_text(bundle_readme(config), encoding="utf-8")
    written.append(readme_path)

    return written


def capture_unit(config: DeploymentConfig, service: CaptureService) -> str:
    lines = [
        "[Unit]",
        f"Description=algo-mm market data capture ({service.name})",
        "Wants=network-online.target",
        "After=network-online.target",
        "",
        "[Service]",
        f"User={config.user}",
        f"Group={config.group}",
        f"WorkingDirectory={config.repo_path}",
        f"EnvironmentFile={config.env_file}",
        f"Environment=MARKET_DATA_ROOT={config.market_data_root}",
        f"Environment=AVRO_CODEC={config.avro_codec}",
    ]
    if service.config_env and service.config_path:
        lines.append(f"Environment={service.config_env}={service.config_path}")
    for key, value in sorted((service.extra_env or {}).items()):
        lines.append(f"Environment={key}={value}")
    lines.extend(
        [
            f"ExecStart={config.repo_path}/target/release/{service.binary}",
            "Restart=always",
            "RestartSec=5",
            "KillSignal=SIGINT",
            "TimeoutStopSec=60",
            "LimitNOFILE=1048576",
            "",
            "[Install]",
            "WantedBy=multi-user.target",
            "",
        ]
    )
    return "\n".join(lines)


def catalog_upload_script(config: DeploymentConfig) -> str:
    if not config.rclone_remote:
        remote_note = "REMOTE=${ALGO_MM_RCLONE_REMOTE:?set ALGO_MM_RCLONE_REMOTE}"
    else:
        remote_note = f"REMOTE={shlex.quote(config.rclone_remote)}"
    return "\n".join(
        [
            "#!/usr/bin/env bash",
            "set -euo pipefail",
            f"cd {shlex.quote(config.repo_path)}",
            f"export PYTHONPATH={shlex.quote(config.repo_path + '/src')}",
            f"MARKET_DATA_ROOT={shlex.quote(config.market_data_root)}",
            f"CATALOG_ROOT={shlex.quote(config.catalog_root)}",
            remote_note,
            "",
            f"{shlex.quote(config.python_bin)} scripts/market_data_catalog.py build \\",
            '  --market-data-root "$MARKET_DATA_ROOT" \\',
            '  --catalog-root "$CATALOG_ROOT" \\',
            "  --closed-only",
            "",
            f"{shlex.quote(config.python_bin)} scripts/market_data_sync.py upload \\",
            '  --market-data-root "$MARKET_DATA_ROOT" \\',
            '  --catalog-root "$CATALOG_ROOT" \\',
            '  --remote "$REMOTE" \\',
            f"  --data-prefix {shlex.quote(config.data_prefix)} \\",
            f"  --catalog-prefix {shlex.quote(config.catalog_prefix)} \\",
            f"  --rclone-bin {shlex.quote(config.rclone_bin)} \\",
            "  --execute",
            "",
        ]
    )


def catalog_upload_unit(config: DeploymentConfig) -> str:
    return "\n".join(
        [
            "[Unit]",
            "Description=algo-mm market data catalog and object-storage upload",
            "Wants=network-online.target",
            "After=network-online.target",
            "",
            "[Service]",
            "Type=oneshot",
            f"User={config.user}",
            f"Group={config.group}",
            f"EnvironmentFile={config.env_file}",
            f"ExecStart=/opt/algo-mm/bin/algo-mm-catalog-upload.sh",
            "TimeoutStartSec=1h",
            "",
        ]
    )


def catalog_upload_timer(config: DeploymentConfig) -> str:
    return "\n".join(
        [
            "[Unit]",
            "Description=run algo-mm catalog upload periodically",
            "",
            "[Timer]",
            "OnBootSec=2min",
            f"OnUnitActiveSec={config.sync_interval}",
            "Unit=algo-mm-catalog-upload.service",
            "",
            "[Install]",
            "WantedBy=timers.target",
            "",
        ]
    )


def env_example(config: DeploymentConfig) -> str:
    lines = [
        f"MARKET_DATA_ROOT={config.market_data_root}",
        f"AVRO_CODEC={config.avro_codec}",
        f"ALGO_MM_CATALOG_ROOT={config.catalog_root}",
        f"ALGO_MM_RCLONE_REMOTE={config.rclone_remote or 'hetzner:your-bucket-name'}",
    ]
    if config.rclone_config_path:
        lines.append(f"RCLONE_CONFIG={config.rclone_config_path}")
    for service in config.capture_services:
        if service.config_env and service.config_path:
            lines.append(f"{service.config_env}={service.config_path}")
        for key, value in sorted((service.extra_env or {}).items()):
            lines.append(f"{key}={value}")
    return "\n".join(lines) + "\n"


def bundle_readme(config: DeploymentConfig) -> str:
    unit_names = "\n".join(f"- `{service.unit_name}`" for service in config.capture_services)
    return f"""# algo-mm Deployment Bundle

Generated files for installing algo-mm capture services on a host.

## Install Sketch

```sh
sudo mkdir -p /opt/algo-mm/bin /etc/algo-mm
sudo cp bin/algo-mm-catalog-upload.sh /opt/algo-mm/bin/
sudo cp etc/algo-mm.env.example {config.env_file}
sudo cp systemd/*.service systemd/*.timer /etc/systemd/system/
sudo systemctl daemon-reload
sudo systemctl enable --now algo-mm-catalog-upload.timer
```

Enable capture units after reviewing `{config.env_file}` and building release binaries in
`{config.repo_path}/target/release`.

## Capture Units

{unit_names if unit_names else "- none configured"}
"""


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(
        prog="deployment-services",
        description="Generate systemd service scaffolding for algo-mm deployments.",
    )
    parser.add_argument("generate", choices=["generate"])
    parser.add_argument("--config", required=True, help="deployment config JSON")
    parser.add_argument("--output-dir", required=True, help="directory to write bundle")
    args = parser.parse_args(argv)
    config = DeploymentConfig.from_file(args.config)
    written = generate_deployment(config, args.output_dir)
    print(json.dumps({"written": [str(path) for path in written]}, indent=2))
    return 0


def _capture_service_from_dict(data: JsonObject) -> CaptureService:
    if not isinstance(data, dict):
        raise ValueError("capture_services entries must be JSON objects")
    name = data.get("name")
    binary = data.get("binary")
    if not isinstance(name, str) or not name:
        raise ValueError("capture service name is required")
    if not isinstance(binary, str) or not binary:
        raise ValueError("capture service binary is required")
    extra_env = data.get("extra_env")
    if extra_env is not None and not isinstance(extra_env, dict):
        raise ValueError("capture service extra_env must be an object")
    return CaptureService(
        name=name,
        binary=binary,
        config_env=_optional_str(data.get("config_env")),
        config_path=_optional_str(data.get("config_path")),
        extra_env={str(key): str(value) for key, value in (extra_env or {}).items()},
    )


def _optional_str(value: Any) -> str | None:
    if value is None:
        return None
    return str(value)


if __name__ == "__main__":
    raise SystemExit(main())
