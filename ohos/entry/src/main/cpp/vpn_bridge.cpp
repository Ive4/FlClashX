#include <napi/native_api.h>
#include <dlfcn.h>
#include <string>
#include <unistd.h>

struct CoreApi {
    void* library = nullptr;
    char* (*runCore)(const char*) = nullptr;
    char* (*startTun)(int, const char*) = nullptr;
    void (*stopTun)() = nullptr;
    void (*stopCore)() = nullptr;
    void (*trimMemory)() = nullptr;
    char* (*enterLightweight)(const char*) = nullptr;
    void (*freeError)(char*) = nullptr;
    char* (*takeOwners)() = nullptr;
    void (*resolveOwner)(unsigned int, int, const char*) = nullptr;
};

static CoreApi goCore;
static CoreApi rustCore;
static CoreApi* activeCore = nullptr;

static const char* CoreLibrary(const std::string& engine) {
    if (engine == "go") return "libflclash.so";
    if (engine == "rust") return "libflclash_rust.so";
    return nullptr;
}

template <typename Function>
static void Bind(CoreApi& api, Function& entry, const char* name) {
    entry = reinterpret_cast<Function>(dlsym(api.library, name));
}

static CoreApi* LoadCore(napi_env env, const std::string& engine) {
    const char* filename = CoreLibrary(engine);
    if (!filename) {
        napi_throw_error(env, nullptr, "Unknown HarmonyOS Core engine");
        return nullptr;
    }
    CoreApi& api = engine == "go" ? goCore : rustCore;
    if (!api.library) {
        api.library = dlopen(filename, RTLD_NOW | RTLD_LOCAL);
        if (!api.library) {
            napi_throw_error(env, nullptr, dlerror());
            return nullptr;
        }
        Bind(api, api.runCore, "FlClashRun");
        Bind(api, api.startTun, "FlClashStartTun");
        Bind(api, api.stopTun, "FlClashStopTun");
        Bind(api, api.stopCore, "FlClashStopCore");
        Bind(api, api.trimMemory, "FlClashTrimMemory");
        Bind(api, api.enterLightweight, "FlClashEnterLightweight");
        Bind(api, api.freeError, "FlClashFree");
        Bind(api, api.takeOwners, "FlClashTakeOwners");
        Bind(api, api.resolveOwner, "FlClashResolveOwner");
    }
    if (!api.runCore || !api.startTun || !api.stopTun || !api.stopCore ||
        !api.trimMemory || !api.enterLightweight || !api.freeError || !api.takeOwners || !api.resolveOwner) {
        napi_throw_error(env, nullptr, "Missing HarmonyOS Core entrypoint");
        return nullptr;
    }
    return &api;
}

enum class Operation { Run, Start, Stop, Lightweight };

struct Work {
    napi_async_work work;
    napi_deferred deferred;
    CoreApi* api;
    Operation operation;
    std::string argument;
    std::string error;
    int fd = -1;
};

static std::string Text(napi_env env, napi_value value) {
    size_t size = 0;
    napi_get_value_string_utf8(env, value, nullptr, 0, &size);
    std::string text(size + 1, '\0');
    napi_get_value_string_utf8(env, value, text.data(), text.size(), &size);
    text.resize(size);
    return text;
}

static void Execute(napi_env, void* data) {
    auto* work = static_cast<Work*>(data);
    auto* api = work->api;
    if (!api) return;
    char* error = nullptr;
    switch (work->operation) {
        case Operation::Run: error = api->runCore(work->argument.c_str()); break;
        case Operation::Start: error = api->startTun(work->fd, work->argument.c_str()); break;
        case Operation::Stop: api->stopTun(); break;
        case Operation::Lightweight: error = api->enterLightweight(work->argument.c_str()); break;
    }
    if (error) { work->error = error; api->freeError(error); }
}

static void Complete(napi_env env, napi_status status, void* data) {
    auto* work = static_cast<Work*>(data);
    if (work->operation == Operation::Run) activeCore = nullptr;
    napi_value value;
    if (work->error.empty() && status == napi_ok) {
        napi_get_undefined(env, &value);
        napi_resolve_deferred(env, work->deferred, value);
    } else {
        napi_value message;
        napi_create_string_utf8(env, work->error.c_str(), NAPI_AUTO_LENGTH, &message);
        napi_create_error(env, nullptr, message, &value);
        napi_reject_deferred(env, work->deferred, value);
    }
    napi_delete_async_work(env, work->work);
    delete work;
}

static napi_value Queue(napi_env env, napi_callback_info info, Operation operation) {
    size_t count = 2;
    napi_value arguments[2]{};
    napi_get_cb_info(env, info, &count, arguments, nullptr, nullptr);
    if (operation == Operation::Run) {
        if (activeCore) {
            napi_throw_error(env, nullptr, "HarmonyOS Core is already running");
            return nullptr;
        }
        activeCore = LoadCore(env, Text(env, arguments[1]));
        if (!activeCore) return nullptr;
    } else if (!activeCore && operation != Operation::Stop) {
        napi_throw_error(env, nullptr, "HarmonyOS Core is not running");
        return nullptr;
    }
    auto* work = new Work();
    work->operation = operation;
    work->api = activeCore;
    if (operation == Operation::Run || operation == Operation::Lightweight) work->argument = Text(env, arguments[0]);
    if (operation == Operation::Start) {
        napi_get_value_int32(env, arguments[0], &work->fd);
        work->argument = Text(env, arguments[1]);
    }
    napi_value promise, name;
    napi_create_promise(env, &work->deferred, &promise);
    napi_create_string_utf8(env, "FlClash Core", NAPI_AUTO_LENGTH, &name);
    const auto status = napi_create_async_work(env, nullptr, name, Execute, Complete, work, &work->work);
    if (status != napi_ok || napi_queue_async_work(env, work->work) != napi_ok) {
        if (status == napi_ok) napi_delete_async_work(env, work->work);
        if (operation == Operation::Run) activeCore = nullptr;
        delete work;
        napi_throw_error(env, nullptr, "Could not queue HarmonyOS Core operation");
        return nullptr;
    }
    return promise;
}

static napi_value Run(napi_env env, napi_callback_info info) { return Queue(env, info, Operation::Run); }
static napi_value Start(napi_env env, napi_callback_info info) { return Queue(env, info, Operation::Start); }
static napi_value Stop(napi_env env, napi_callback_info info) { return Queue(env, info, Operation::Stop); }
static napi_value Lightweight(napi_env env, napi_callback_info info) { return Queue(env, info, Operation::Lightweight); }

static napi_value IsEngineAvailable(napi_env env, napi_callback_info info) {
    size_t count = 1;
    napi_value argument{};
    napi_get_cb_info(env, info, &count, &argument, nullptr, nullptr);
    const char* filename = count == 1 ? CoreLibrary(Text(env, argument)) : nullptr;
    Dl_info module{};
    bool available = false;
    // The HAP extracts both cores beside this bridge. Probing must not start a runtime in the UI process.
    if (filename && dladdr(reinterpret_cast<const void*>(&IsEngineAvailable), &module) && module.dli_fname) {
        std::string path(module.dli_fname);
        const auto separator = path.rfind('/');
        if (separator != std::string::npos) {
            path.replace(separator + 1, std::string::npos, filename);
            available = access(path.c_str(), R_OK) == 0;
        }
    }
    napi_value value;
    napi_get_boolean(env, available, &value);
    return value;
}

static napi_value Close(napi_env env, napi_callback_info) {
    if (activeCore) activeCore->stopCore();
    napi_value value;
    napi_get_undefined(env, &value);
    return value;
}

static napi_value TrimMemory(napi_env env, napi_callback_info) {
    if (activeCore) activeCore->trimMemory();
    napi_value value;
    napi_get_undefined(env, &value);
    return value;
}

static napi_value TakeOwners(napi_env env, napi_callback_info) {
    char* data = activeCore ? activeCore->takeOwners() : nullptr;
    napi_value value;
    napi_create_string_utf8(env, data ? data : "[]", NAPI_AUTO_LENGTH, &value);
    if (data) activeCore->freeError(data);
    return value;
}

static napi_value ResolveOwner(napi_env env, napi_callback_info info) {
    size_t count = 3;
    napi_value arguments[3];
    napi_get_cb_info(env, info, &count, arguments, nullptr, nullptr);
    unsigned int id = 0;
    int uid = -1;
    napi_get_value_uint32(env, arguments[0], &id);
    napi_get_value_int32(env, arguments[1], &uid);
    if (activeCore) activeCore->resolveOwner(id, uid, Text(env, arguments[2]).c_str());
    napi_value value;
    napi_get_undefined(env, &value);
    return value;
}

static napi_value Init(napi_env env, napi_value exports) {
    napi_property_descriptor properties[] = {
        {"isEngineAvailable", nullptr, IsEngineAvailable, nullptr, nullptr, nullptr, napi_default, nullptr},
        {"runCore", nullptr, Run, nullptr, nullptr, nullptr, napi_default, nullptr},
        {"startTun", nullptr, Start, nullptr, nullptr, nullptr, napi_default, nullptr},
        {"stopTun", nullptr, Stop, nullptr, nullptr, nullptr, napi_default, nullptr},
        {"stopCore", nullptr, Close, nullptr, nullptr, nullptr, napi_default, nullptr},
        {"trimMemory", nullptr, TrimMemory, nullptr, nullptr, nullptr, napi_default, nullptr},
        {"enterLightweight", nullptr, Lightweight, nullptr, nullptr, nullptr, napi_default, nullptr},
        {"takeOwners", nullptr, TakeOwners, nullptr, nullptr, nullptr, napi_default, nullptr},
        {"resolveOwner", nullptr, ResolveOwner, nullptr, nullptr, nullptr, napi_default, nullptr},
    };
    napi_define_properties(env, exports, sizeof(properties) / sizeof(properties[0]), properties);
    return exports;
}

static napi_module module = {1, 0, nullptr, Init, "flclash_vpn", nullptr, {0}};
extern "C" __attribute__((constructor)) void RegisterVpnModule() { napi_module_register(&module); }
