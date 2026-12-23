/*
 * Minimal OpenFX image-effect plugin used by the host tests
 * (src/ofx/mod.rs): "Test Gain Invert". Written against the raw C ABI so
 * it needs no OFX headers. Exercises the property, image-effect,
 * parameter (variadic getters) and multithread suites.
 */
#include <string.h>

typedef int OfxStatus;
typedef void *H;
typedef struct { double x1, y1, x2, y2; } RectD;

typedef struct {
    H host;
    const void *(*fetchSuite)(H host, const char *name, int version);
} OfxHost;

typedef struct {
    const char *pluginApi;
    int apiVersion;
    const char *pluginIdentifier;
    unsigned int versionMajor, versionMinor;
    void (*setHost)(OfxHost *host);
    OfxStatus (*mainEntry)(const char *action, const void *handle, H inArgs, H outArgs);
} OfxPlugin;

typedef struct {
    OfxStatus (*propSetPointer)(H, const char *, int, void *);
    OfxStatus (*propSetString)(H, const char *, int, const char *);
    OfxStatus (*propSetDouble)(H, const char *, int, double);
    OfxStatus (*propSetInt)(H, const char *, int, int);
    OfxStatus (*propSetPointerN)(H, const char *, int, void *const *);
    OfxStatus (*propSetStringN)(H, const char *, int, const char *const *);
    OfxStatus (*propSetDoubleN)(H, const char *, int, const double *);
    OfxStatus (*propSetIntN)(H, const char *, int, const int *);
    OfxStatus (*propGetPointer)(H, const char *, int, void **);
    OfxStatus (*propGetString)(H, const char *, int, char **);
    OfxStatus (*propGetDouble)(H, const char *, int, double *);
    OfxStatus (*propGetInt)(H, const char *, int, int *);
    OfxStatus (*propGetPointerN)(H, const char *, int, void **);
    OfxStatus (*propGetStringN)(H, const char *, int, char **);
    OfxStatus (*propGetDoubleN)(H, const char *, int, double *);
    OfxStatus (*propGetIntN)(H, const char *, int, int *);
    OfxStatus (*propReset)(H, const char *);
    OfxStatus (*propGetDimension)(H, const char *, int *);
} PropSuite;

typedef struct {
    OfxStatus (*getPropertySet)(H, H *);
    OfxStatus (*getParamSet)(H, H *);
    OfxStatus (*clipDefine)(H, const char *, H *);
    OfxStatus (*clipGetHandle)(H, const char *, H *, H *);
    OfxStatus (*clipGetPropertySet)(H, H *);
    OfxStatus (*clipGetImage)(H, double, const RectD *, H *);
    OfxStatus (*clipReleaseImage)(H);
    OfxStatus (*clipGetRegionOfDefinition)(H, double, RectD *);
    int (*abort)(H);
    OfxStatus (*imageMemoryAlloc)(H, size_t, H *);
    OfxStatus (*imageMemoryFree)(H);
    OfxStatus (*imageMemoryLock)(H, void **);
    OfxStatus (*imageMemoryUnlock)(H);
} EffectSuite;

typedef struct {
    OfxStatus (*paramDefine)(H, const char *, const char *, H *);
    OfxStatus (*paramGetHandle)(H, const char *, H *, H *);
    OfxStatus (*paramSetGetPropertySet)(H, H *);
    OfxStatus (*paramGetPropertySet)(H, H *);
    OfxStatus (*paramGetValue)(H, ...);
    OfxStatus (*paramGetValueAtTime)(H, double, ...);
    /* remaining functions unused */
} ParamSuite;

typedef void (ThreadFn)(unsigned int, unsigned int, void *);
typedef struct {
    OfxStatus (*multiThread)(ThreadFn *, unsigned int, void *);
    OfxStatus (*numCPUs)(unsigned int *);
} ThreadSuite;

static OfxHost *gHost;
static const PropSuite *P;
static const EffectSuite *E;
static const ParamSuite *PA;
static const ThreadSuite *T;

static void setHost(OfxHost *h)
{
    gHost = h;
}

struct Job {
    float *src, *dst;
    int w, h, srcRow, dstRow;
    double gain;
    int invert, redOnly;
};

static void work(unsigned int i, unsigned int n, void *arg)
{
    struct Job *j = (struct Job *)arg;
    int y0 = j->h * (int)i / (int)n, y1 = j->h * ((int)i + 1) / (int)n;
    for (int y = y0; y < y1; y++) {
        float *s = (float *)((char *)j->src + (long)y * j->srcRow);
        float *d = (float *)((char *)j->dst + (long)y * j->dstRow);
        for (int x = 0; x < j->w; x++) {
            float *p = s + x * 4, *o = d + x * 4;
            float a = p[3];
            for (int c = 0; c < 3; c++) {
                float v = (float)(p[c] * j->gain);
                if (j->invert && (!j->redOnly || c == 0))
                    v = a - v;
                o[c] = v;
            }
            o[3] = a;
        }
    }
}

static OfxStatus render(const void *effect, H inArgs)
{
    double time = 0;
    P->propGetDouble(inArgs, "OfxPropTime", 0, &time);
    H src, dst, srcImg, dstImg, params, pg, pi, pc;
    if (E->clipGetHandle((H)effect, "Source", &src, 0) || E->clipGetHandle((H)effect, "Output", &dst, 0))
        return 1;
    if (E->clipGetImage(src, time, 0, &srcImg))
        return 1;
    if (E->clipGetImage(dst, time, 0, &dstImg)) {
        E->clipReleaseImage(srcImg);
        return 1;
    }
    E->getParamSet((H)effect, &params);
    PA->paramGetHandle(params, "gain", &pg, 0);
    PA->paramGetHandle(params, "invert", &pi, 0);
    PA->paramGetHandle(params, "channel", &pc, 0);
    struct Job j;
    memset(&j, 0, sizeof j);
    PA->paramGetValueAtTime(pg, time, &j.gain);
    PA->paramGetValue(pi, &j.invert);
    PA->paramGetValue(pc, &j.redOnly);
    int b[4];
    P->propGetIntN(srcImg, "OfxImagePropBounds", 4, b);
    j.w = b[2] - b[0];
    j.h = b[3] - b[1];
    P->propGetPointer(srcImg, "OfxImagePropData", 0, (void **)&j.src);
    P->propGetPointer(dstImg, "OfxImagePropData", 0, (void **)&j.dst);
    P->propGetInt(srcImg, "OfxImagePropRowBytes", 0, &j.srcRow);
    P->propGetInt(dstImg, "OfxImagePropRowBytes", 0, &j.dstRow);
    T->multiThread(work, 3, &j);
    E->clipReleaseImage(srcImg);
    E->clipReleaseImage(dstImg);
    return 0;
}

static OfxStatus mainEntry(const char *action, const void *handle, H inArgs, H outArgs)
{
    (void)outArgs;
    if (!strcmp(action, "OfxActionLoad")) {
        P = (const PropSuite *)gHost->fetchSuite(gHost->host, "OfxPropertySuite", 1);
        E = (const EffectSuite *)gHost->fetchSuite(gHost->host, "OfxImageEffectSuite", 1);
        PA = (const ParamSuite *)gHost->fetchSuite(gHost->host, "OfxParameterSuite", 1);
        T = (const ThreadSuite *)gHost->fetchSuite(gHost->host, "OfxMultiThreadSuite", 1);
        if (!P || !E || !PA || !T)
            return 4; /* missing host feature */
        /* check the host identifies itself */
        char *name = 0;
        if (P->propGetString(gHost->host, "OfxPropName", 0, &name) || !name)
            return 1;
        return 0;
    }
    if (!strcmp(action, "OfxActionDescribe")) {
        H props;
        E->getPropertySet((H)handle, &props);
        P->propSetString(props, "OfxPropLabel", 0, "Test Gain Invert");
        P->propSetString(props, "OfxImageEffectPluginPropGrouping", 0, "Motionsmith Test");
        P->propSetString(props, "OfxImageEffectPropSupportedContexts", 0, "OfxImageEffectContextFilter");
        P->propSetString(props, "OfxImageEffectPropSupportedPixelDepths", 0, "OfxBitDepthFloat");
        return 0;
    }
    if (!strcmp(action, "OfxImageEffectActionDescribeInContext")) {
        H clip, params, p;
        E->clipDefine((H)handle, "Source", &clip);
        P->propSetString(clip, "OfxImageEffectPropSupportedComponents", 0, "OfxImageComponentRGBA");
        E->clipDefine((H)handle, "Output", &clip);
        P->propSetString(clip, "OfxImageEffectPropSupportedComponents", 0, "OfxImageComponentRGBA");
        E->getParamSet((H)handle, &params);
        PA->paramDefine(params, "OfxParamTypeDouble", "gain", &p);
        P->propSetDouble(p, "OfxParamPropDefault", 0, 1.0);
        P->propSetDouble(p, "OfxParamPropMin", 0, 0.0);
        P->propSetDouble(p, "OfxParamPropMax", 0, 4.0);
        P->propSetString(p, "OfxPropLabel", 0, "Gain");
        PA->paramDefine(params, "OfxParamTypeBoolean", "invert", &p);
        P->propSetInt(p, "OfxParamPropDefault", 0, 1);
        PA->paramDefine(params, "OfxParamTypeChoice", "channel", &p);
        P->propSetString(p, "OfxParamPropChoiceOption", 0, "All");
        P->propSetString(p, "OfxParamPropChoiceOption", 1, "Red only");
        return 0;
    }
    if (!strcmp(action, "OfxImageEffectActionRender"))
        return render(handle, inArgs);
    return 14; /* reply default */
}

static OfxPlugin plugin = {"OfxImageEffectPluginAPI", 1, "net.motionsmith.test.gaininvert", 1, 0, setHost, mainEntry};

__attribute__((visibility("default"))) int OfxGetNumberOfPlugins(void)
{
    return 1;
}

__attribute__((visibility("default"))) OfxPlugin *OfxGetPlugin(int nth)
{
    return nth == 0 ? &plugin : 0;
}
