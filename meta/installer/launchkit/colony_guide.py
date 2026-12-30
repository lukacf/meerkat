"""Select an existing native Guide binding from the operator's terminal."""

import hashlib
import os
from pathlib import Path
import re
import sys


def add_guide_host(parser):
    parser.add_argument("--guide-host", nargs=4, metavar=("FILE", "PROVIDER", "MODEL", "REALM:BINDING"),
                        help="with --colony, pin the Guide to a private Linux host config and named binding")


def guide_inputs(selection):
    """Keep the original config under the existing Guide runtime's custody."""
    if selection is None:
        return {}

    from .meta_host_startup import ExactFile, _ModelConfiguration, _read
    from .schema import DEFAULT_MODELS, check_model_provider

    file, provider, model, reference = selection
    realm, _, binding = reference.partition(":")
    if provider not in DEFAULT_MODELS or not re.fullmatch(r"[a-zA-Z0-9][a-zA-Z0-9._:/-]{0,99}", model):
        raise ValueError("Choose a Guide provider and model ID.")
    check_model_provider(provider, model)
    if not all(re.fullmatch(r"[A-Za-z0-9._-]{1,4096}", name) for name in (realm, binding)):
        raise ValueError("Use REALM:BINDING with the names from the Guide's model config.")
    root = os.environ.get("XDG_CONFIG_HOME", "")
    path = Path(file)
    if sys.platform != "linux" or not Path(root).is_absolute() or not path.is_absolute():
        raise ValueError("--guide-host requires Linux, an absolute config path and an absolute XDG_CONFIG_HOME.")
    try:
        # Core alone interprets the native config and resolves credentials.
        pin = ExactFile(path, hashlib.sha256(_read(path, 256 * 1024)).hexdigest())
        custody = _ModelConfiguration.observe({"host_config": pin.pin(), "credential_config_root": root})
        custody.require_environment()
    except (OSError, ValueError):
        raise ValueError("Use the original private Guide config, its private folder and a private "
                         "XDG_CONFIG_HOME owned by this user.") from None
    return {"_model_route": {"provider": provider, "model": model, "meerkat_config_path": str(path),
                             "auth_binding": {"realm": realm, "binding": binding}},
            "_model_custody": custody}
