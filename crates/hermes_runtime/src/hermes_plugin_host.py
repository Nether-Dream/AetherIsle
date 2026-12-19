import asyncio
import contextlib
import importlib.util
import inspect
import json
import os
import pathlib
import sys
import traceback

root = pathlib.Path(sys.argv[1]).resolve()
plugin_name = sys.argv[2]
protocol = sys.stdout
sys.stdout = sys.stderr
sys.path.insert(0, str(root))
registered = {}
registered_hooks = {}
warnings = []


class PluginContext:
    def __init__(self):
        self.name = plugin_name
        self.plugin_dir = root
        self.data_dir = root.parent.parent / "plugin-data" / root.name

    def register_tool(self, *args, **kwargs):
        names = ("name", "toolset", "schema", "handler", "check_fn", "requires_env", "is_async")
        values = dict(kwargs)
        for key, value in zip(names, args):
            values.setdefault(key, value)
        name = values.get("name")
        schema = values.get("schema")
        handler = values.get("handler")
        if not isinstance(name, str) or not name or not isinstance(schema, dict) or not callable(handler):
            warnings.append("ignored invalid register_tool call")
            return
        check = values.get("check_fn")
        if callable(check):
            try:
                if not check():
                    return
            except Exception as error:
                warnings.append("tool check_fn failed for " + name + ": " + str(error))
                return
        required_env = values.get("requires_env", ())
        if isinstance(required_env, str):
            required_env = (required_env,)
        if isinstance(required_env, (tuple, list)):
            missing = [key for key in required_env if isinstance(key, str) and not os.environ.get(key)]
            if missing:
                warnings.append("tool " + name + " needs environment variables: " + ", ".join(missing))
                return
        parameters = schema.get("parameters", schema.get("input_schema", schema))
        if not isinstance(parameters, dict):
            warnings.append("ignored tool with invalid parameters schema: " + name)
            return
        description = values.get("description") or schema.get("description") or ""
        registered[name] = {"description": str(description), "parameters": parameters, "handler": handler}

    def register_hook(self, name, callback):
        if not isinstance(name, str) or not callable(callback):
            warnings.append("ignored invalid register_hook call")
            return
        if name not in ("pre_tool_call", "post_tool_call"):
            warnings.append("hook not supported by this host: " + name)
            return
        registered_hooks.setdefault(name, []).append(callback)

    def register_skill(self, name, path):
        warnings.append("dynamic register_skill is not supported; place Agent Skills under skills/<name>/")

    def __getattr__(self, name):
        if name.startswith("register_"):
            def unsupported(*args, **kwargs):
                warnings.append("plugin API not supported by this host: " + name)
            return unsupported
        if name == "has_capability":
            return lambda *args, **kwargs: False
        raise AttributeError(name)


def emit(value):
    protocol.write(json.dumps(value, ensure_ascii=False, separators=(",", ":")) + "\n")
    protocol.flush()


try:
    module_spec = importlib.util.spec_from_file_location("aiws_hermes_plugin", root / "__init__.py", submodule_search_locations=[str(root)])
    if module_spec is None or module_spec.loader is None:
        raise RuntimeError("plugin module could not be loaded")
    module = importlib.util.module_from_spec(module_spec)
    sys.modules[module_spec.name] = module
    with contextlib.redirect_stdout(sys.stderr):
        module_spec.loader.exec_module(module)
        register = getattr(module, "register", None)
        if not callable(register):
            raise RuntimeError("plugin __init__.py must define register(ctx)")
        register(PluginContext())
    tool_rows = [{"name": name, "description": item["description"], "parameters": item["parameters"]} for name, item in registered.items()]
    emit({"kind": "ready", "tools": tool_rows, "hooks": list(registered_hooks), "warnings": warnings})
except Exception as error:
    emit({"kind": "error", "warnings": [str(error), traceback.format_exc(limit=5)]})
    raise SystemExit(1)

for raw in sys.stdin:
    try:
        request = json.loads(raw)
        if request.get("kind") == "hook":
            hook_name = request.get("name")
            payload = request.get("payload")
            results = []
            if isinstance(payload, dict):
                payload["telemetry_schema_version"] = "hermes.observer.v1"
                for callback in registered_hooks.get(hook_name, ()):
                    try:
                        try:
                            signature = inspect.signature(callback)
                            if not any(parameter.kind == inspect.Parameter.VAR_KEYWORD for parameter in signature.parameters.values()):
                                kwargs = {key: value for key, value in payload.items() if key in signature.parameters}
                            else:
                                kwargs = payload
                        except (TypeError, ValueError):
                            kwargs = payload
                        with contextlib.redirect_stdout(sys.stderr):
                            result = callback(**kwargs)
                            if inspect.isawaitable(result):
                                result = asyncio.run(result)
                        results.append(result)
                    except Exception as error:
                        warnings.append("hook " + str(hook_name) + " failed: " + str(error))
                        if hook_name == "pre_tool_call":
                            results.append({"action": "block", "message": "pre_tool_call plugin callback raised " + type(error).__name__ + ": " + (str(error)[:200] or "callback failed")})
                        else:
                            results.append(None)
            emit({"results": results})
            continue
        tool_name = request.get("tool")
        item = registered.get(tool_name)
        if item is None:
            emit({"error": "unknown plugin tool: " + str(tool_name)})
            continue
        arguments = request.get("arguments")
        if not isinstance(arguments, dict):
            emit({"error": "tool arguments must be an object"})
            continue
        kwargs = {"task_id": request.get("session_id"), "session_id": request.get("session_id")}
        handler = item["handler"]
        with contextlib.redirect_stdout(sys.stderr):
            try:
                signature = inspect.signature(handler)
                if not any(parameter.kind == inspect.Parameter.VAR_KEYWORD for parameter in signature.parameters.values()):
                    kwargs = {key: value for key, value in kwargs.items() if key in signature.parameters}
            except (TypeError, ValueError):
                kwargs = {}
            result = handler(arguments, **kwargs)
            if inspect.isawaitable(result):
                result = asyncio.run(result)
        decoded = result
        if isinstance(result, str):
            try:
                decoded = json.loads(result)
            except ValueError:
                pass
        is_error = isinstance(decoded, dict) and "error" in decoded
        emit({"result": result, "is_error": is_error})
    except Exception as error:
        emit({"error": str(error) or type(error).__name__})
