// Keeps a picture decoded by Vulkan Video on the GPU all the way to the
// screen, for a presenter that draws with Vulkan on the decoder's own
// device (SDL's Vulkan renderer, given that device).
//
// A 4:2:0 picture is copied as it is: SDL draws a two-plane 4:2:0 picture
// itself. SDL has no 4:4:4 texture, so a 4:4:4 picture's planes are copied
// into pictures of the presenter's own, one a plane, and a small compute
// shader (shaders/yuv444.wgsl) turns them into RGBA in the picture SDL
// draws. Both happen in one submission; the shader's matrix is the
// caller's, so the colors match the other paths'.
//
// The decoder's pictures stay the decoder's: it uses them as references,
// reuses them from a pool, and moves them between layouts as it works. So
// each picture to be shown is copied, on the GPU, into one of two pictures
// the presenter owns, and the decoder's is handed straight back. The copy
// waits for the decode it depends on (the frame's timeline semaphore), and
// this waits for the copy (a fence), so what the presenter draws from is
// complete, and nothing the presenter does later touches the decoder. Two
// pictures, so the one a draw may still be reading is never the one being
// written.
//
// Everything here runs on the presenter's thread, between its own
// renderer's calls, on the queue that renderer uses: Vulkan wants one
// thread at a time on a queue, and the decoder submits on its own (this
// refuses a device whose decode queue is the graphics queue).
//
// A picture shown at another size than the stream's goes through one more
// shader (shaders/scale.wgsl), from the picture taken into one of two
// pictures of exactly the size shown, which SDL then draws one to one:
// SDL's own drawing has only bilinear filtering, and no way to run a
// shader of ours inside it. At one to one this is never run.
//
// Built only where the Vulkan headers are (build.rs defines
// PACE_HAVE_VULKAN); elsewhere pace_vk_info() says no and the viewer
// copies pictures through system memory as before.

#include <stdarg.h>
#include <stddef.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>

#include <libavutil/buffer.h>
#include <libavutil/frame.h>
#include <libavutil/hwcontext.h>
#include <libavutil/mem.h>

// What a presenter needs to draw with the decoder's device.
struct pace_vk_info {
    void *instance;        // VkInstance
    void *physical_device; // VkPhysicalDevice
    void *device;          // VkDevice
    uint32_t graphics_family;
    void *get_instance_proc_addr; // PFN_vkGetInstanceProcAddr
};

struct pace_vk_presenter;

static void vk_err(char *err, size_t errlen, const char *fmt, ...) {
    if (!err || errlen == 0) return;
    va_list args;
    va_start(args, fmt);
    vsnprintf(err, errlen, fmt, args);
    va_end(args);
}

#ifdef PACE_HAVE_VULKAN

#include <libavutil/hwcontext_vulkan.h>

#include "scale_spv.h"
#include "yuv444_spv.h"

#define PICTURES 2

// What the shader is given besides its pictures (shaders/yuv444.wgsl).
struct shader_params {
    float matrix[12];
    uint32_t paired;
    uint32_t pad[3];
};

// What the scaler is given besides its pictures (shaders/scale.wgsl).
struct scale_params {
    float matrix[12];
    float size[2];
    uint32_t yuv;
    uint32_t pad;
};

// The scaler's shader and its pictures, of the size shown.
struct scaler {
    VkShaderModule shader;
    VkDescriptorSetLayout set_layout;
    VkPipelineLayout pipeline_layout;
    VkPipeline pipeline;
    VkDescriptorPool descriptor_pool;
    VkDescriptorSet set[PICTURES];
    VkCommandBuffer cmd[PICTURES];
    VkFence fence[PICTURES];
    int bound_index[PICTURES];
    uint64_t bound_gen[PICTURES];
    VkImage image[PICTURES];
    VkDeviceMemory memory[PICTURES];
    VkImageView view[PICTURES];
    int width, height;
    int next;
};

struct pace_vk_presenter {
    AVBufferRef *device_ref;
    VkDevice dev;
    VkPhysicalDevice phys;
    VkQueue queue;
    uint32_t family;
    VkCommandPool pool;
    VkCommandBuffer cmd[PICTURES];
    VkFence fence[PICTURES];
    VkImage image[PICTURES];
    VkDeviceMemory memory[PICTURES];
    int width, height;
    int next;
    uint64_t gen;
    // The decoder's format the pictures were made for: two-plane 4:2:0,
    // or a 4:4:4 one, when the pictures are RGBA and these hold the
    // planes, their views and the shader's views of the pictures.
    VkFormat source;
    int planes; // 0 for 4:2:0, else the 4:4:4 picture's plane count
    VkImage plane[3];
    VkDeviceMemory plane_memory[3];
    VkImageView plane_view[3];
    VkImageView view[PICTURES];
    // A 4:2:0 picture's planes, for the scaler.
    VkImageView luma_view[PICTURES];
    VkImageView chroma_view[PICTURES];
    struct scaler scaler;
    // The shader, made at the first 4:4:4 picture.
    VkShaderModule shader;
    VkDescriptorSetLayout set_layout;
    VkPipelineLayout pipeline_layout;
    VkPipeline pipeline;
    VkDescriptorPool descriptor_pool;
    VkDescriptorSet set[PICTURES];
    int computes; // the queue family runs compute shaders

    PFN_vkGetPhysicalDeviceMemoryProperties GetPhysicalDeviceMemoryProperties;
    PFN_vkGetDeviceQueue GetDeviceQueue;
    PFN_vkCreateCommandPool CreateCommandPool;
    PFN_vkDestroyCommandPool DestroyCommandPool;
    PFN_vkAllocateCommandBuffers AllocateCommandBuffers;
    PFN_vkBeginCommandBuffer BeginCommandBuffer;
    PFN_vkEndCommandBuffer EndCommandBuffer;
    PFN_vkCmdPipelineBarrier CmdPipelineBarrier;
    PFN_vkCmdCopyImage CmdCopyImage;
    PFN_vkQueueSubmit QueueSubmit;
    PFN_vkQueueWaitIdle QueueWaitIdle;
    PFN_vkCreateFence CreateFence;
    PFN_vkDestroyFence DestroyFence;
    PFN_vkWaitForFences WaitForFences;
    PFN_vkResetFences ResetFences;
    PFN_vkCreateImage CreateImage;
    PFN_vkDestroyImage DestroyImage;
    PFN_vkGetImageMemoryRequirements GetImageMemoryRequirements;
    PFN_vkAllocateMemory AllocateMemory;
    PFN_vkFreeMemory FreeMemory;
    PFN_vkBindImageMemory BindImageMemory;
    PFN_vkDeviceWaitIdle DeviceWaitIdle;
    PFN_vkCreateImageView CreateImageView;
    PFN_vkDestroyImageView DestroyImageView;
    PFN_vkCreateShaderModule CreateShaderModule;
    PFN_vkDestroyShaderModule DestroyShaderModule;
    PFN_vkCreateDescriptorSetLayout CreateDescriptorSetLayout;
    PFN_vkDestroyDescriptorSetLayout DestroyDescriptorSetLayout;
    PFN_vkCreatePipelineLayout CreatePipelineLayout;
    PFN_vkDestroyPipelineLayout DestroyPipelineLayout;
    PFN_vkCreateComputePipelines CreateComputePipelines;
    PFN_vkDestroyPipeline DestroyPipeline;
    PFN_vkCreateDescriptorPool CreateDescriptorPool;
    PFN_vkDestroyDescriptorPool DestroyDescriptorPool;
    PFN_vkAllocateDescriptorSets AllocateDescriptorSets;
    PFN_vkUpdateDescriptorSets UpdateDescriptorSets;
    PFN_vkCmdBindPipeline CmdBindPipeline;
    PFN_vkCmdBindDescriptorSets CmdBindDescriptorSets;
    PFN_vkCmdPushConstants CmdPushConstants;
    PFN_vkCmdDispatch CmdDispatch;
};

static AVVulkanDeviceContext *vulkan_of(AVBufferRef *device) {
    if (!device) return NULL;
    AVHWDeviceContext *ctx = (AVHWDeviceContext *)device->data;
    return ctx->type == AV_HWDEVICE_TYPE_VULKAN ? ctx->hwctx : NULL;
}

static int has(const char *const *names, int count, const char *name) {
    for (int i = 0; i < count; i++)
        if (names[i] && !strcmp(names[i], name)) return 1;
    return 0;
}

// Fills `out` and returns 1 when `device` is a Vulkan device a presenter
// can draw with: opened with a surface and a swapchain, and with a graphics
// queue the decoder does not submit on.
int pace_vk_info(AVBufferRef *device, struct pace_vk_info *out) {
    AVVulkanDeviceContext *hw = vulkan_of(device);
    if (!hw) return 0;
    if (!has(hw->enabled_inst_extensions, hw->nb_enabled_inst_extensions, "VK_KHR_surface") ||
        !has(hw->enabled_dev_extensions, hw->nb_enabled_dev_extensions, "VK_KHR_swapchain") ||
        !has(hw->enabled_dev_extensions, hw->nb_enabled_dev_extensions,
             "VK_KHR_sampler_ycbcr_conversion"))
        return 0;
    int graphics = -1;
    for (int i = 0; i < hw->nb_qf; i++) {
        if (!(hw->qf[i].flags & VK_QUEUE_GRAPHICS_BIT)) continue;
        // A queue family that also decodes is one the decoder's thread
        // submits on; two threads on one queue is not allowed.
        if (hw->qf[i].flags & VK_QUEUE_VIDEO_DECODE_BIT_KHR) continue;
        graphics = hw->qf[i].idx;
        break;
    }
    if (graphics < 0) return 0;
    out->instance = hw->inst;
    out->physical_device = hw->phys_dev;
    out->device = hw->act_dev;
    out->graphics_family = (uint32_t)graphics;
    out->get_instance_proc_addr = (void *)hw->get_proc_addr;
    return 1;
}

static void destroy_pictures(struct pace_vk_presenter *p) {
    for (int i = 0; i < PICTURES; i++) {
        if (p->luma_view[i]) p->DestroyImageView(p->dev, p->luma_view[i], NULL);
        if (p->chroma_view[i]) p->DestroyImageView(p->dev, p->chroma_view[i], NULL);
        p->luma_view[i] = VK_NULL_HANDLE;
        p->chroma_view[i] = VK_NULL_HANDLE;
        if (p->view[i]) p->DestroyImageView(p->dev, p->view[i], NULL);
        if (p->image[i]) p->DestroyImage(p->dev, p->image[i], NULL);
        if (p->memory[i]) p->FreeMemory(p->dev, p->memory[i], NULL);
        p->view[i] = VK_NULL_HANDLE;
        p->image[i] = VK_NULL_HANDLE;
        p->memory[i] = VK_NULL_HANDLE;
    }
    for (int i = 0; i < 3; i++) {
        if (p->plane_view[i]) p->DestroyImageView(p->dev, p->plane_view[i], NULL);
        if (p->plane[i]) p->DestroyImage(p->dev, p->plane[i], NULL);
        if (p->plane_memory[i]) p->FreeMemory(p->dev, p->plane_memory[i], NULL);
        p->plane_view[i] = VK_NULL_HANDLE;
        p->plane[i] = VK_NULL_HANDLE;
        p->plane_memory[i] = VK_NULL_HANDLE;
    }
    p->width = p->height = 0;
    p->source = VK_FORMAT_UNDEFINED;
    p->planes = 0;
}

static void destroy_shader(struct pace_vk_presenter *p) {
    // The sets go with their pool.
    if (p->descriptor_pool) p->DestroyDescriptorPool(p->dev, p->descriptor_pool, NULL);
    if (p->pipeline) p->DestroyPipeline(p->dev, p->pipeline, NULL);
    if (p->pipeline_layout) p->DestroyPipelineLayout(p->dev, p->pipeline_layout, NULL);
    if (p->set_layout) p->DestroyDescriptorSetLayout(p->dev, p->set_layout, NULL);
    if (p->shader) p->DestroyShaderModule(p->dev, p->shader, NULL);
    p->descriptor_pool = VK_NULL_HANDLE;
    p->pipeline = VK_NULL_HANDLE;
    p->pipeline_layout = VK_NULL_HANDLE;
    p->set_layout = VK_NULL_HANDLE;
    p->shader = VK_NULL_HANDLE;
}

static void destroy_shown(struct pace_vk_presenter *p) {
    struct scaler *s = &p->scaler;
    for (int i = 0; i < PICTURES; i++) {
        if (s->view[i]) p->DestroyImageView(p->dev, s->view[i], NULL);
        if (s->image[i]) p->DestroyImage(p->dev, s->image[i], NULL);
        if (s->memory[i]) p->FreeMemory(p->dev, s->memory[i], NULL);
        s->view[i] = VK_NULL_HANDLE;
        s->image[i] = VK_NULL_HANDLE;
        s->memory[i] = VK_NULL_HANDLE;
        s->bound_gen[i] = 0;
    }
    s->width = s->height = 0;
}

static void destroy_scaler(struct pace_vk_presenter *p) {
    struct scaler *s = &p->scaler;
    destroy_shown(p);
    for (int i = 0; i < PICTURES; i++) {
        if (s->fence[i]) p->DestroyFence(p->dev, s->fence[i], NULL);
    }
    if (s->descriptor_pool) p->DestroyDescriptorPool(p->dev, s->descriptor_pool, NULL);
    if (s->pipeline) p->DestroyPipeline(p->dev, s->pipeline, NULL);
    if (s->pipeline_layout) p->DestroyPipelineLayout(p->dev, s->pipeline_layout, NULL);
    if (s->set_layout) p->DestroyDescriptorSetLayout(p->dev, s->set_layout, NULL);
    if (s->shader) p->DestroyShaderModule(p->dev, s->shader, NULL);
    memset(s, 0, sizeof *s);
}

void pace_vk_presenter_free(struct pace_vk_presenter *p) {
    if (!p) return;
    if (p->dev) {
        // Nothing of the presenter's may still be in a draw when it goes.
        p->QueueWaitIdle(p->queue);
        destroy_pictures(p);
        destroy_shader(p);
        destroy_scaler(p);
        for (int i = 0; i < PICTURES; i++) {
            if (p->fence[i]) p->DestroyFence(p->dev, p->fence[i], NULL);
        }
        if (p->pool) p->DestroyCommandPool(p->dev, p->pool, NULL);
    }
    av_buffer_unref(&p->device_ref);
    av_free(p);
}

struct pace_vk_presenter *pace_vk_presenter_new(AVBufferRef *device, char *err, size_t errlen) {
    struct pace_vk_info info;
    if (!pace_vk_info(device, &info)) {
        vk_err(err, errlen, "the decoder's device cannot present");
        return NULL;
    }
    AVVulkanDeviceContext *hw = vulkan_of(device);
    struct pace_vk_presenter *p = av_mallocz(sizeof *p);
    if (!p) {
        vk_err(err, errlen, "out of memory");
        return NULL;
    }
    p->device_ref = av_buffer_ref(device);
    p->dev = hw->act_dev;
    p->phys = hw->phys_dev;
    p->family = info.graphics_family;
    // libavutil lists a family for what it uses it for, so whether the
    // graphics family also runs compute shaders is asked of Vulkan.
    PFN_vkGetPhysicalDeviceQueueFamilyProperties families =
        (PFN_vkGetPhysicalDeviceQueueFamilyProperties)hw->get_proc_addr(
            hw->inst, "vkGetPhysicalDeviceQueueFamilyProperties");
    if (families) {
        VkQueueFamilyProperties props[16];
        uint32_t count = 16;
        families(p->phys, &count, props);
        p->computes = p->family < count && (props[p->family].queueFlags & VK_QUEUE_COMPUTE_BIT);
    }

    PFN_vkGetDeviceProcAddr device_proc =
        (PFN_vkGetDeviceProcAddr)hw->get_proc_addr(hw->inst, "vkGetDeviceProcAddr");
    p->GetPhysicalDeviceMemoryProperties = (PFN_vkGetPhysicalDeviceMemoryProperties)hw->get_proc_addr(
        hw->inst, "vkGetPhysicalDeviceMemoryProperties");
    if (!p->device_ref || !device_proc || !p->GetPhysicalDeviceMemoryProperties) {
        vk_err(err, errlen, "the Vulkan loader is missing a function");
        av_buffer_unref(&p->device_ref);
        av_free(p);
        return NULL;
    }
    int missing = 0;
#define LOAD(name) missing |= !(p->name = (PFN_vk##name)device_proc(p->dev, "vk" #name))
    LOAD(GetDeviceQueue);
    LOAD(CreateCommandPool);
    LOAD(DestroyCommandPool);
    LOAD(AllocateCommandBuffers);
    LOAD(BeginCommandBuffer);
    LOAD(EndCommandBuffer);
    LOAD(CmdPipelineBarrier);
    LOAD(CmdCopyImage);
    LOAD(QueueSubmit);
    LOAD(QueueWaitIdle);
    LOAD(CreateFence);
    LOAD(DestroyFence);
    LOAD(WaitForFences);
    LOAD(ResetFences);
    LOAD(CreateImage);
    LOAD(DestroyImage);
    LOAD(GetImageMemoryRequirements);
    LOAD(AllocateMemory);
    LOAD(FreeMemory);
    LOAD(BindImageMemory);
    LOAD(DeviceWaitIdle);
    LOAD(CreateImageView);
    LOAD(DestroyImageView);
    LOAD(CreateShaderModule);
    LOAD(DestroyShaderModule);
    LOAD(CreateDescriptorSetLayout);
    LOAD(DestroyDescriptorSetLayout);
    LOAD(CreatePipelineLayout);
    LOAD(DestroyPipelineLayout);
    LOAD(CreateComputePipelines);
    LOAD(DestroyPipeline);
    LOAD(CreateDescriptorPool);
    LOAD(DestroyDescriptorPool);
    LOAD(AllocateDescriptorSets);
    LOAD(UpdateDescriptorSets);
    LOAD(CmdBindPipeline);
    LOAD(CmdBindDescriptorSets);
    LOAD(CmdPushConstants);
    LOAD(CmdDispatch);
#undef LOAD
    if (missing) {
        vk_err(err, errlen, "the Vulkan device is missing a function");
        av_buffer_unref(&p->device_ref);
        av_free(p);
        return NULL;
    }

    // The same queue the renderer draws on (its first), used from the same
    // thread.
    p->GetDeviceQueue(p->dev, p->family, 0, &p->queue);
    VkCommandPoolCreateInfo pool = {
        .sType = VK_STRUCTURE_TYPE_COMMAND_POOL_CREATE_INFO,
        .flags = VK_COMMAND_POOL_CREATE_RESET_COMMAND_BUFFER_BIT,
        .queueFamilyIndex = p->family,
    };
    VkFenceCreateInfo fence = {.sType = VK_STRUCTURE_TYPE_FENCE_CREATE_INFO};
    VkResult r = p->CreateCommandPool(p->dev, &pool, NULL, &p->pool);
    if (r == VK_SUCCESS) {
        VkCommandBufferAllocateInfo alloc = {
            .sType = VK_STRUCTURE_TYPE_COMMAND_BUFFER_ALLOCATE_INFO,
            .commandPool = p->pool,
            .level = VK_COMMAND_BUFFER_LEVEL_PRIMARY,
            .commandBufferCount = PICTURES,
        };
        r = p->AllocateCommandBuffers(p->dev, &alloc, p->cmd);
    }
    for (int i = 0; r == VK_SUCCESS && i < PICTURES; i++) {
        r = p->CreateFence(p->dev, &fence, NULL, &p->fence[i]);
    }
    if (r != VK_SUCCESS) {
        vk_err(err, errlen, "cannot set up the presenter's copies (Vulkan error %d)", (int)r);
        pace_vk_presenter_free(p);
        return NULL;
    }
    return p;
}

// Makes one image in GPU memory, and a view of it when `view` is given.
static int make_image(struct pace_vk_presenter *p, int width, int height, VkFormat format,
                      VkImageUsageFlags usage, VkImage *image, VkDeviceMemory *memory,
                      VkImageView *view, char *err, size_t errlen) {
    VkPhysicalDeviceMemoryProperties types;
    p->GetPhysicalDeviceMemoryProperties(p->phys, &types);
    VkImageCreateInfo info = {
        .sType = VK_STRUCTURE_TYPE_IMAGE_CREATE_INFO,
        // A two-plane picture is also read a plane at a time, by the
        // scaler, which takes a view of each plane in a format of its own.
        .flags = format == VK_FORMAT_G8_B8R8_2PLANE_420_UNORM ? VK_IMAGE_CREATE_MUTABLE_FORMAT_BIT : 0,
        .imageType = VK_IMAGE_TYPE_2D,
        .format = format,
        .extent = {(uint32_t)width, (uint32_t)height, 1},
        .mipLevels = 1,
        .arrayLayers = 1,
        .samples = VK_SAMPLE_COUNT_1_BIT,
        .tiling = VK_IMAGE_TILING_OPTIMAL,
        .usage = usage,
        .sharingMode = VK_SHARING_MODE_EXCLUSIVE,
        .initialLayout = VK_IMAGE_LAYOUT_UNDEFINED,
    };
    VkResult r = p->CreateImage(p->dev, &info, NULL, image);
    if (r != VK_SUCCESS) {
        vk_err(err, errlen, "cannot make a picture on the GPU (Vulkan error %d)", (int)r);
        return 0;
    }
    VkMemoryRequirements need;
    p->GetImageMemoryRequirements(p->dev, *image, &need);
    uint32_t type = UINT32_MAX;
    for (uint32_t t = 0; t < types.memoryTypeCount; t++) {
        if ((need.memoryTypeBits & (1u << t)) &&
            (types.memoryTypes[t].propertyFlags & VK_MEMORY_PROPERTY_DEVICE_LOCAL_BIT)) {
            type = t;
            break;
        }
    }
    VkMemoryAllocateInfo alloc = {
        .sType = VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO,
        .allocationSize = need.size,
        .memoryTypeIndex = type,
    };
    r = type == UINT32_MAX ? VK_ERROR_OUT_OF_DEVICE_MEMORY
                           : p->AllocateMemory(p->dev, &alloc, NULL, memory);
    if (r == VK_SUCCESS) r = p->BindImageMemory(p->dev, *image, *memory, 0);
    if (r != VK_SUCCESS) {
        vk_err(err, errlen, "no GPU memory for a picture (Vulkan error %d)", (int)r);
        return 0;
    }
    if (!view) return 1;
    VkImageViewCreateInfo v = {
        .sType = VK_STRUCTURE_TYPE_IMAGE_VIEW_CREATE_INFO,
        .image = *image,
        .viewType = VK_IMAGE_VIEW_TYPE_2D,
        .format = format,
        .subresourceRange = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1},
    };
    r = p->CreateImageView(p->dev, &v, NULL, view);
    if (r != VK_SUCCESS) {
        vk_err(err, errlen, "cannot view a picture on the GPU (Vulkan error %d)", (int)r);
        return 0;
    }
    return 1;
}

// The shader and what it is bound with, made once.
static int make_shader(struct pace_vk_presenter *p, char *err, size_t errlen) {
    if (p->pipeline) return 1;
    VkShaderModuleCreateInfo module = {
        .sType = VK_STRUCTURE_TYPE_SHADER_MODULE_CREATE_INFO,
        .codeSize = sizeof pace_yuv444_spv,
        .pCode = pace_yuv444_spv,
    };
    VkDescriptorSetLayoutBinding bindings[4];
    for (uint32_t i = 0; i < 4; i++) {
        bindings[i] = (VkDescriptorSetLayoutBinding){
            .binding = i,
            .descriptorType =
                i < 3 ? VK_DESCRIPTOR_TYPE_SAMPLED_IMAGE : VK_DESCRIPTOR_TYPE_STORAGE_IMAGE,
            .descriptorCount = 1,
            .stageFlags = VK_SHADER_STAGE_COMPUTE_BIT,
        };
    }
    VkDescriptorSetLayoutCreateInfo set_layout = {
        .sType = VK_STRUCTURE_TYPE_DESCRIPTOR_SET_LAYOUT_CREATE_INFO,
        .bindingCount = 4,
        .pBindings = bindings,
    };
    VkPushConstantRange params = {VK_SHADER_STAGE_COMPUTE_BIT, 0, sizeof(struct shader_params)};
    VkResult r = p->CreateShaderModule(p->dev, &module, NULL, &p->shader);
    if (r == VK_SUCCESS)
        r = p->CreateDescriptorSetLayout(p->dev, &set_layout, NULL, &p->set_layout);
    if (r == VK_SUCCESS) {
        VkPipelineLayoutCreateInfo layout = {
            .sType = VK_STRUCTURE_TYPE_PIPELINE_LAYOUT_CREATE_INFO,
            .setLayoutCount = 1,
            .pSetLayouts = &p->set_layout,
            .pushConstantRangeCount = 1,
            .pPushConstantRanges = &params,
        };
        r = p->CreatePipelineLayout(p->dev, &layout, NULL, &p->pipeline_layout);
    }
    if (r == VK_SUCCESS) {
        VkComputePipelineCreateInfo pipeline = {
            .sType = VK_STRUCTURE_TYPE_COMPUTE_PIPELINE_CREATE_INFO,
            .stage =
                {
                    .sType = VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO,
                    .stage = VK_SHADER_STAGE_COMPUTE_BIT,
                    .module = p->shader,
                    .pName = "main",
                },
            .layout = p->pipeline_layout,
        };
        r = p->CreateComputePipelines(p->dev, VK_NULL_HANDLE, 1, &pipeline, NULL, &p->pipeline);
    }
    if (r == VK_SUCCESS) {
        VkDescriptorPoolSize sizes[2] = {
            {VK_DESCRIPTOR_TYPE_SAMPLED_IMAGE, 3 * PICTURES},
            {VK_DESCRIPTOR_TYPE_STORAGE_IMAGE, PICTURES},
        };
        VkDescriptorPoolCreateInfo pool = {
            .sType = VK_STRUCTURE_TYPE_DESCRIPTOR_POOL_CREATE_INFO,
            .maxSets = PICTURES,
            .poolSizeCount = 2,
            .pPoolSizes = sizes,
        };
        r = p->CreateDescriptorPool(p->dev, &pool, NULL, &p->descriptor_pool);
    }
    if (r == VK_SUCCESS) {
        VkDescriptorSetLayout layouts[PICTURES];
        for (int i = 0; i < PICTURES; i++) layouts[i] = p->set_layout;
        VkDescriptorSetAllocateInfo alloc = {
            .sType = VK_STRUCTURE_TYPE_DESCRIPTOR_SET_ALLOCATE_INFO,
            .descriptorPool = p->descriptor_pool,
            .descriptorSetCount = PICTURES,
            .pSetLayouts = layouts,
        };
        r = p->AllocateDescriptorSets(p->dev, &alloc, p->set);
    }
    if (r != VK_SUCCESS) {
        vk_err(err, errlen, "cannot set up the 4:4:4 shader (Vulkan error %d)", (int)r);
        destroy_shader(p);
        return 0;
    }
    return 1;
}

// The format of plane `i` of a 4:4:4 format: what it is copied into.
static VkFormat plane_format(VkFormat source, int i) {
    return source == VK_FORMAT_G8_B8R8_2PLANE_444_UNORM && i == 1 ? VK_FORMAT_R8G8_UNORM
                                                                 : VK_FORMAT_R8_UNORM;
}

// Makes the presenter's own pictures, of the decoder's size: for 4:2:0 in
// the decoder's format, for 4:4:4 in RGBA, with an image a plane to copy
// the decoder's into.
static int make_pictures(struct pace_vk_presenter *p, int width, int height, VkFormat format,
                         char *err, size_t errlen) {
    p->QueueWaitIdle(p->queue);
    destroy_pictures(p);
    int planes = format == VK_FORMAT_G8_B8R8_2PLANE_444_UNORM   ? 2
                 : format == VK_FORMAT_G8_B8_R8_3PLANE_444_UNORM ? 3
                                                                  : 0;
    if (planes && !make_shader(p, err, errlen)) return 0;
    for (int i = 0; i < PICTURES; i++) {
        int made = planes ? make_image(p, width, height, VK_FORMAT_R8G8B8A8_UNORM,
                                       VK_IMAGE_USAGE_SAMPLED_BIT | VK_IMAGE_USAGE_STORAGE_BIT,
                                       &p->image[i], &p->memory[i], &p->view[i], err, errlen)
                          : make_image(p, width, height, format,
                                       VK_IMAGE_USAGE_SAMPLED_BIT | VK_IMAGE_USAGE_TRANSFER_DST_BIT,
                                       &p->image[i], &p->memory[i], NULL, err, errlen);
        if (!made) return 0;
        static const VkImageAspectFlagBits each[2] = {VK_IMAGE_ASPECT_PLANE_0_BIT,
                                                      VK_IMAGE_ASPECT_PLANE_1_BIT};
        static const VkFormat formats[2] = {VK_FORMAT_R8_UNORM, VK_FORMAT_R8G8_UNORM};
        VkImageView *views[2] = {&p->luma_view[i], &p->chroma_view[i]};
        for (int plane = 0; !planes && plane < 2; plane++) {
            VkImageViewCreateInfo v = {
                .sType = VK_STRUCTURE_TYPE_IMAGE_VIEW_CREATE_INFO,
                .image = p->image[i],
                .viewType = VK_IMAGE_VIEW_TYPE_2D,
                .format = formats[plane],
                .subresourceRange = {each[plane], 0, 1, 0, 1},
            };
            VkResult r = p->CreateImageView(p->dev, &v, NULL, views[plane]);
            if (r != VK_SUCCESS) {
                vk_err(err, errlen, "cannot view a picture's plane (Vulkan error %d)", (int)r);
                return 0;
            }
        }
    }
    for (int i = 0; i < planes; i++) {
        if (!make_image(p, width, height, plane_format(format, i),
                        VK_IMAGE_USAGE_SAMPLED_BIT | VK_IMAGE_USAGE_TRANSFER_DST_BIT, &p->plane[i],
                        &p->plane_memory[i], &p->plane_view[i], err, errlen))
            return 0;
    }
    if (planes) {
        // Each picture's set: the planes (the second again as the third
        // when U and V share it), then the picture written.
        for (int i = 0; i < PICTURES; i++) {
            VkDescriptorImageInfo images[4];
            for (int b = 0; b < 3; b++)
                images[b] = (VkDescriptorImageInfo){
                    .imageView = p->plane_view[b < planes ? b : 1],
                    .imageLayout = VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL,
                };
            images[3] = (VkDescriptorImageInfo){
                .imageView = p->view[i],
                .imageLayout = VK_IMAGE_LAYOUT_GENERAL,
            };
            VkWriteDescriptorSet writes[4];
            for (uint32_t b = 0; b < 4; b++)
                writes[b] = (VkWriteDescriptorSet){
                    .sType = VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET,
                    .dstSet = p->set[i],
                    .dstBinding = b,
                    .descriptorCount = 1,
                    .descriptorType = b < 3 ? VK_DESCRIPTOR_TYPE_SAMPLED_IMAGE
                                            : VK_DESCRIPTOR_TYPE_STORAGE_IMAGE,
                    .pImageInfo = &images[b],
                };
            p->UpdateDescriptorSets(p->dev, 4, writes, 0, NULL);
        }
    }
    p->width = width;
    p->height = height;
    p->source = format;
    p->planes = planes;
    p->next = 0;
    p->gen++;
    return 1;
}

static VkImageMemoryBarrier barrier(VkImage image, VkImageLayout from, VkImageLayout to,
                                    VkAccessFlags src, VkAccessFlags dst) {
    VkImageMemoryBarrier b = {
        .sType = VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER,
        .srcAccessMask = src,
        .dstAccessMask = dst,
        .oldLayout = from,
        .newLayout = to,
        .srcQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED,
        .dstQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED,
        .image = image,
        .subresourceRange = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1},
    };
    return b;
}

// Records the copy of a 4:2:0 picture into `dst`, a picture of the same
// format, left ready to sample.
static void record_copy(struct pace_vk_presenter *p, VkCommandBuffer cmd, AVVkFrame *picture,
                        VkImage dst, int width, int height) {
    VkImageMemoryBarrier before[2] = {
        barrier(picture->img[0], picture->layout[0], VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL, 0,
                VK_ACCESS_TRANSFER_READ_BIT),
        // What the presenter's picture held is not needed.
        barrier(dst, VK_IMAGE_LAYOUT_UNDEFINED, VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL, 0,
                VK_ACCESS_TRANSFER_WRITE_BIT),
    };
    p->CmdPipelineBarrier(cmd,
                          VK_PIPELINE_STAGE_TRANSFER_BIT | VK_PIPELINE_STAGE_FRAGMENT_SHADER_BIT |
                              VK_PIPELINE_STAGE_COMPUTE_SHADER_BIT,
                          VK_PIPELINE_STAGE_TRANSFER_BIT, 0, 0, NULL, 0, NULL, 2, before);
    VkImageCopy planes[2] = {
        {
            .srcSubresource = {VK_IMAGE_ASPECT_PLANE_0_BIT, 0, 0, 1},
            .dstSubresource = {VK_IMAGE_ASPECT_PLANE_0_BIT, 0, 0, 1},
            .extent = {(uint32_t)width, (uint32_t)height, 1},
        },
        {
            .srcSubresource = {VK_IMAGE_ASPECT_PLANE_1_BIT, 0, 0, 1},
            .dstSubresource = {VK_IMAGE_ASPECT_PLANE_1_BIT, 0, 0, 1},
            .extent = {(uint32_t)(width + 1) / 2, (uint32_t)(height + 1) / 2, 1},
        },
    };
    p->CmdCopyImage(cmd, picture->img[0], VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL, dst,
                    VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL, 2, planes);
    VkImageMemoryBarrier after =
        barrier(dst, VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL, VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL,
                VK_ACCESS_TRANSFER_WRITE_BIT, VK_ACCESS_SHADER_READ_BIT);
    p->CmdPipelineBarrier(cmd, VK_PIPELINE_STAGE_TRANSFER_BIT,
                          VK_PIPELINE_STAGE_FRAGMENT_SHADER_BIT |
                              VK_PIPELINE_STAGE_COMPUTE_SHADER_BIT,
                          0, 0, NULL, 0, NULL, 1, &after);
}

// Records a 4:4:4 picture's planes copied into the presenter's, then the
// shader writing them as RGBA into picture `index`, left ready to sample.
static void record_convert(struct pace_vk_presenter *p, VkCommandBuffer cmd, AVVkFrame *picture,
                           int index, int width, int height, const float matrix[12]) {
    VkImageMemoryBarrier before[4];
    before[0] = barrier(picture->img[0], picture->layout[0], VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL, 0,
                        VK_ACCESS_TRANSFER_READ_BIT);
    for (int i = 0; i < p->planes; i++)
        before[1 + i] = barrier(p->plane[i], VK_IMAGE_LAYOUT_UNDEFINED,
                                VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL, 0, VK_ACCESS_TRANSFER_WRITE_BIT);
    // Waits for the previous frame's compute read of `plane[i]` on this queue.
    p->CmdPipelineBarrier(cmd, VK_PIPELINE_STAGE_TRANSFER_BIT | VK_PIPELINE_STAGE_COMPUTE_SHADER_BIT,
                          VK_PIPELINE_STAGE_TRANSFER_BIT, 0, 0, NULL, 0, NULL,
                          (uint32_t)(1 + p->planes), before);
    static const VkImageAspectFlagBits aspects[3] = {
        VK_IMAGE_ASPECT_PLANE_0_BIT, VK_IMAGE_ASPECT_PLANE_1_BIT, VK_IMAGE_ASPECT_PLANE_2_BIT};
    for (int i = 0; i < p->planes; i++) {
        VkImageCopy plane = {
            .srcSubresource = {aspects[i], 0, 0, 1},
            .dstSubresource = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 0, 1},
            .extent = {(uint32_t)width, (uint32_t)height, 1},
        };
        p->CmdCopyImage(cmd, picture->img[0], VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL, p->plane[i],
                        VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL, 1, &plane);
    }
    VkImageMemoryBarrier ready[4];
    for (int i = 0; i < p->planes; i++)
        ready[i] = barrier(p->plane[i], VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL,
                           VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL, VK_ACCESS_TRANSFER_WRITE_BIT,
                           VK_ACCESS_SHADER_READ_BIT);
    // What the picture held is not needed, once the renderer's last draw
    // from it (an earlier submission on this queue) is done.
    ready[p->planes] = barrier(p->image[index], VK_IMAGE_LAYOUT_UNDEFINED, VK_IMAGE_LAYOUT_GENERAL,
                               0, VK_ACCESS_SHADER_WRITE_BIT);
    p->CmdPipelineBarrier(cmd,
                          VK_PIPELINE_STAGE_TRANSFER_BIT | VK_PIPELINE_STAGE_FRAGMENT_SHADER_BIT |
                              VK_PIPELINE_STAGE_COMPUTE_SHADER_BIT,
                          VK_PIPELINE_STAGE_COMPUTE_SHADER_BIT, 0, 0, NULL, 0, NULL,
                          (uint32_t)(p->planes + 1), ready);
    struct shader_params params = {.paired = p->planes == 2};
    memcpy(params.matrix, matrix, sizeof params.matrix);
    p->CmdBindPipeline(cmd, VK_PIPELINE_BIND_POINT_COMPUTE, p->pipeline);
    p->CmdBindDescriptorSets(cmd, VK_PIPELINE_BIND_POINT_COMPUTE, p->pipeline_layout, 0, 1,
                             &p->set[index], 0, NULL);
    p->CmdPushConstants(cmd, p->pipeline_layout, VK_SHADER_STAGE_COMPUTE_BIT, 0, sizeof params,
                        &params);
    // 16x16 a group (the shader's workgroup size).
    p->CmdDispatch(cmd, (uint32_t)(width + 15) / 16, (uint32_t)(height + 15) / 16, 1);
    VkImageMemoryBarrier after =
        barrier(p->image[index], VK_IMAGE_LAYOUT_GENERAL, VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL,
                VK_ACCESS_SHADER_WRITE_BIT, VK_ACCESS_SHADER_READ_BIT);
    p->CmdPipelineBarrier(cmd, VK_PIPELINE_STAGE_COMPUTE_SHADER_BIT,
                          VK_PIPELINE_STAGE_FRAGMENT_SHADER_BIT |
                              VK_PIPELINE_STAGE_COMPUTE_SHADER_BIT,
                          0, 0, NULL, 0, NULL, 1, &after);
}

// Copies the picture in `frame` (a Vulkan frame from this presenter's
// device: two planes, 4:2:0; or 4:4:4 in two or three planes) into one of
// the presenter's own, waits until it is there, and returns that picture's
// index (0 or 1), or -1 with `err` filled. A 4:2:0 picture keeps its
// format; a 4:4:4 one becomes RGBA (`*rgba` is set) through `matrix`, the
// rows taking (Y, U, V, 1) to R, G and B. `*remade` is set when the
// presenter's pictures were made anew (the first frame, a new size or
// format), so whatever wrapped the old ones is stale: `images` then holds
// the new VkImage handles.
int pace_vk_presenter_take(struct pace_vk_presenter *p, AVFrame *frame, const float matrix[12],
                            uint64_t images[PICTURES], int *remade, int *rgba, char *err,
                            size_t errlen) {
    *remade = 0;
    *rgba = 0;
    if (!frame || frame->format != AV_PIX_FMT_VULKAN || !frame->hw_frames_ctx) {
        vk_err(err, errlen, "not a picture on the GPU");
        return -1;
    }
    AVHWFramesContext *frames = (AVHWFramesContext *)frame->hw_frames_ctx->data;
    AVVulkanFramesContext *vk = frames->hwctx;
    AVVulkanDeviceContext *hw = frames->device_ctx->hwctx;
    AVVkFrame *picture = (AVVkFrame *)frame->data[0];
    if (hw->act_dev != p->dev) {
        vk_err(err, errlen, "the picture is on another device than the presenter's");
        return -1;
    }
    VkFormat format = vk->format[0];
    int known = (frames->sw_format == AV_PIX_FMT_NV12 &&
                 format == VK_FORMAT_G8_B8R8_2PLANE_420_UNORM) ||
                (frames->sw_format == AV_PIX_FMT_NV24 &&
                 format == VK_FORMAT_G8_B8R8_2PLANE_444_UNORM) ||
                (frames->sw_format == AV_PIX_FMT_YUV444P &&
                 format == VK_FORMAT_G8_B8_R8_3PLANE_444_UNORM);
    if (!known || !(vk->usage & VK_IMAGE_USAGE_TRANSFER_SRC_BIT) ||
        picture->img[1] != VK_NULL_HANDLE) {
        vk_err(err, errlen, "the decoder's pictures are not ones the presenter can copy");
        return -1;
    }
    int full = format != VK_FORMAT_G8_B8R8_2PLANE_420_UNORM;
    if (full && !p->computes) {
        vk_err(err, errlen, "the renderer's queue runs no compute shaders, which 4:4:4 needs");
        return -1;
    }
    // The decoder's surfaces are padded to its block size; the picture is
    // the frame's own size, rounded up to even for 4:2:0, whose images
    // Vulkan makes only at even sizes. It is copied out of the decoder's
    // image, so it can be no larger than that image.
    int width = frame->width, height = frame->height;
    if (!full) {
        width = (width + 1) & ~1;
        height = (height + 1) & ~1;
    }
    if (width <= 0 || height <= 0 || width > frames->width || height > frames->height) {
        vk_err(err, errlen, "the decoder returned a %dx%d picture in a %dx%d image", frame->width,
               frame->height, frames->width, frames->height);
        return -1;
    }
    if (width != p->width || height != p->height || format != p->source) {
        if (!make_pictures(p, width, height, format, err, errlen)) {
            destroy_pictures(p);
            return -1;
        }
        *remade = 1;
    }
    for (int i = 0; i < PICTURES; i++) images[i] = (uint64_t)p->image[i];
    *rgba = full;
    int index = p->next;
    VkImage dst = p->image[index];
    VkCommandBuffer cmd = p->cmd[index];

    VkCommandBufferBeginInfo begin = {
        .sType = VK_STRUCTURE_TYPE_COMMAND_BUFFER_BEGIN_INFO,
        .flags = VK_COMMAND_BUFFER_USAGE_ONE_TIME_SUBMIT_BIT,
    };
    VkResult r = p->BeginCommandBuffer(cmd, &begin);
    if (r != VK_SUCCESS) {
        vk_err(err, errlen, "cannot record the copy (Vulkan error %d)", (int)r);
        return -1;
    }

    // The frame's layout, semaphore and its value are the decoder's too:
    // read and changed under its lock, as libavutil asks.
    vk->lock_frame(frames, picture);
    if (full)
        record_convert(p, cmd, picture, index, width, height, matrix);
    else
        record_copy(p, cmd, picture, dst, width, height);
    r = p->EndCommandBuffer(cmd);

    // After the decode that fills the picture (its semaphore at its present
    // value), and before whatever the decoder does with it next (the value
    // after).
    uint64_t wait_value = picture->sem_value[0];
    uint64_t signal_value = wait_value + 1;
    VkPipelineStageFlags wait_stage = VK_PIPELINE_STAGE_TRANSFER_BIT;
    VkTimelineSemaphoreSubmitInfo timeline = {
        .sType = VK_STRUCTURE_TYPE_TIMELINE_SEMAPHORE_SUBMIT_INFO,
        .waitSemaphoreValueCount = 1,
        .pWaitSemaphoreValues = &wait_value,
        .signalSemaphoreValueCount = 1,
        .pSignalSemaphoreValues = &signal_value,
    };
    VkSubmitInfo submit = {
        .sType = VK_STRUCTURE_TYPE_SUBMIT_INFO,
        .pNext = &timeline,
        .waitSemaphoreCount = 1,
        .pWaitSemaphores = &picture->sem[0],
        .pWaitDstStageMask = &wait_stage,
        .commandBufferCount = 1,
        .pCommandBuffers = &cmd,
        .signalSemaphoreCount = 1,
        .pSignalSemaphores = &picture->sem[0],
    };
    if (r == VK_SUCCESS) r = p->QueueSubmit(p->queue, 1, &submit, p->fence[index]);
    if (r == VK_SUCCESS) {
        picture->layout[0] = VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL;
        picture->access[0] = VK_ACCESS_TRANSFER_READ_BIT;
        picture->sem_value[0] = signal_value;
    }
    vk->unlock_frame(frames, picture);
    if (r != VK_SUCCESS) {
        vk_err(err, errlen, "cannot submit the copy (Vulkan error %d)", (int)r);
        return -1;
    }
    // Wait for decode and copy to finish before SDL draws and presents:
    // presenting while the graphics queue is still blocked on the decoder's
    // timeline semaphore lets Xwayland flip a stale swapchain image first.
    r = p->WaitForFences(p->dev, 1, &p->fence[index], VK_TRUE, 1000000000ull);
    p->ResetFences(p->dev, 1, &p->fence[index]);
    if (r != VK_SUCCESS) {
        vk_err(err, errlen, "the copy did not finish (Vulkan error %d)", (int)r);
        return -1;
    }
    p->next = (index + 1) % PICTURES;
    return index;
}

// The scaler's shader and what it is bound with, made at the first picture
// shown at another size.
static int make_scaler(struct pace_vk_presenter *p, char *err, size_t errlen) {
    struct scaler *s = &p->scaler;
    if (s->pipeline) return 1;
    VkShaderModuleCreateInfo module = {
        .sType = VK_STRUCTURE_TYPE_SHADER_MODULE_CREATE_INFO,
        .codeSize = sizeof pace_scale_spv,
        .pCode = pace_scale_spv,
    };
    VkDescriptorSetLayoutBinding bindings[3];
    for (uint32_t i = 0; i < 3; i++) {
        bindings[i] = (VkDescriptorSetLayoutBinding){
            .binding = i,
            .descriptorType =
                i < 2 ? VK_DESCRIPTOR_TYPE_SAMPLED_IMAGE : VK_DESCRIPTOR_TYPE_STORAGE_IMAGE,
            .descriptorCount = 1,
            .stageFlags = VK_SHADER_STAGE_COMPUTE_BIT,
        };
    }
    VkDescriptorSetLayoutCreateInfo set_layout = {
        .sType = VK_STRUCTURE_TYPE_DESCRIPTOR_SET_LAYOUT_CREATE_INFO,
        .bindingCount = 3,
        .pBindings = bindings,
    };
    VkPushConstantRange params = {VK_SHADER_STAGE_COMPUTE_BIT, 0, sizeof(struct scale_params)};
    VkResult r = p->CreateShaderModule(p->dev, &module, NULL, &s->shader);
    if (r == VK_SUCCESS)
        r = p->CreateDescriptorSetLayout(p->dev, &set_layout, NULL, &s->set_layout);
    if (r == VK_SUCCESS) {
        VkPipelineLayoutCreateInfo layout = {
            .sType = VK_STRUCTURE_TYPE_PIPELINE_LAYOUT_CREATE_INFO,
            .setLayoutCount = 1,
            .pSetLayouts = &s->set_layout,
            .pushConstantRangeCount = 1,
            .pPushConstantRanges = &params,
        };
        r = p->CreatePipelineLayout(p->dev, &layout, NULL, &s->pipeline_layout);
    }
    if (r == VK_SUCCESS) {
        VkComputePipelineCreateInfo pipeline = {
            .sType = VK_STRUCTURE_TYPE_COMPUTE_PIPELINE_CREATE_INFO,
            .stage =
                {
                    .sType = VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO,
                    .stage = VK_SHADER_STAGE_COMPUTE_BIT,
                    .module = s->shader,
                    .pName = "main",
                },
            .layout = s->pipeline_layout,
        };
        r = p->CreateComputePipelines(p->dev, VK_NULL_HANDLE, 1, &pipeline, NULL, &s->pipeline);
    }
    if (r == VK_SUCCESS) {
        VkDescriptorPoolSize sizes[2] = {
            {VK_DESCRIPTOR_TYPE_SAMPLED_IMAGE, 2 * PICTURES},
            {VK_DESCRIPTOR_TYPE_STORAGE_IMAGE, PICTURES},
        };
        VkDescriptorPoolCreateInfo pool = {
            .sType = VK_STRUCTURE_TYPE_DESCRIPTOR_POOL_CREATE_INFO,
            .maxSets = PICTURES,
            .poolSizeCount = 2,
            .pPoolSizes = sizes,
        };
        r = p->CreateDescriptorPool(p->dev, &pool, NULL, &s->descriptor_pool);
    }
    if (r == VK_SUCCESS) {
        VkDescriptorSetLayout layouts[PICTURES];
        for (int i = 0; i < PICTURES; i++) layouts[i] = s->set_layout;
        VkDescriptorSetAllocateInfo alloc = {
            .sType = VK_STRUCTURE_TYPE_DESCRIPTOR_SET_ALLOCATE_INFO,
            .descriptorPool = s->descriptor_pool,
            .descriptorSetCount = PICTURES,
            .pSetLayouts = layouts,
        };
        r = p->AllocateDescriptorSets(p->dev, &alloc, s->set);
    }
    if (r == VK_SUCCESS) {
        VkCommandBufferAllocateInfo alloc = {
            .sType = VK_STRUCTURE_TYPE_COMMAND_BUFFER_ALLOCATE_INFO,
            .commandPool = p->pool,
            .level = VK_COMMAND_BUFFER_LEVEL_PRIMARY,
            .commandBufferCount = PICTURES,
        };
        r = p->AllocateCommandBuffers(p->dev, &alloc, s->cmd);
    }
    VkFenceCreateInfo fence = {.sType = VK_STRUCTURE_TYPE_FENCE_CREATE_INFO};
    for (int i = 0; r == VK_SUCCESS && i < PICTURES; i++) {
        r = p->CreateFence(p->dev, &fence, NULL, &s->fence[i]);
    }
    if (r != VK_SUCCESS) {
        vk_err(err, errlen, "cannot set up the scaler (Vulkan error %d)", (int)r);
        destroy_scaler(p);
        return 0;
    }
    return 1;
}

// Draws picture `index`, of `width` x `height` stream pixels (within the
// picture taken last), through the scaler into one of two pictures of
// `out_w` x `out_h`, waits until it is there, and returns that picture's
// index (0 or 1), or -1 with `err` filled. `*remade` is set when those
// pictures were made anew (the first time, a new size), and `images` then
// holds their VkImage handles, RGBA, to wrap. `matrix` is the picture's,
// as for pace_vk_presenter_take, used for a 4:2:0 picture.
int pace_vk_presenter_scale(struct pace_vk_presenter *p, int index, int width, int height,
                             int out_w, int out_h, const float matrix[12],
                             uint64_t images[PICTURES], int *remade, char *err, size_t errlen) {
    *remade = 0;
    struct scaler *s = &p->scaler;
    if (index < 0 || index >= PICTURES || !p->image[index] || width <= 0 || height <= 0 ||
        width > p->width || height > p->height || out_w <= 0 || out_h <= 0) {
        vk_err(err, errlen, "no picture to scale");
        return -1;
    }
    if (!p->computes) {
        vk_err(err, errlen, "the renderer's queue runs no compute shaders, which scaling needs");
        return -1;
    }
    if (!make_scaler(p, err, errlen)) return -1;
    if (out_w != s->width || out_h != s->height) {
        p->QueueWaitIdle(p->queue);
        destroy_shown(p);
        for (int i = 0; i < PICTURES; i++) {
            if (!make_image(p, out_w, out_h, VK_FORMAT_R8G8B8A8_UNORM,
                            VK_IMAGE_USAGE_SAMPLED_BIT | VK_IMAGE_USAGE_STORAGE_BIT, &s->image[i],
                            &s->memory[i], &s->view[i], err, errlen)) {
                destroy_shown(p);
                return -1;
            }
        }
        s->width = out_w;
        s->height = out_h;
        s->next = 0;
        *remade = 1;
    }
    for (int i = 0; i < PICTURES; i++) images[i] = (uint64_t)s->image[i];
    int yuv = p->planes == 0;
    int out = s->next;
    if (s->bound_gen[out] != p->gen || s->bound_index[out] != index) {
        VkDescriptorImageInfo bound[3] = {
            {.imageView = yuv ? p->luma_view[index] : p->view[index],
             .imageLayout = VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL},
            {.imageView = yuv ? p->chroma_view[index] : p->view[index],
             .imageLayout = VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL},
            {.imageView = s->view[out], .imageLayout = VK_IMAGE_LAYOUT_GENERAL},
        };
        VkWriteDescriptorSet writes[3];
        for (uint32_t b = 0; b < 3; b++)
            writes[b] = (VkWriteDescriptorSet){
                .sType = VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET,
                .dstSet = s->set[out],
                .dstBinding = b,
                .descriptorCount = 1,
                .descriptorType =
                    b < 2 ? VK_DESCRIPTOR_TYPE_SAMPLED_IMAGE : VK_DESCRIPTOR_TYPE_STORAGE_IMAGE,
                .pImageInfo = &bound[b],
            };
        p->UpdateDescriptorSets(p->dev, 3, writes, 0, NULL);
        s->bound_index[out] = index;
        s->bound_gen[out] = p->gen;
    }

    VkCommandBuffer cmd = s->cmd[out];
    VkCommandBufferBeginInfo begin = {
        .sType = VK_STRUCTURE_TYPE_COMMAND_BUFFER_BEGIN_INFO,
        .flags = VK_COMMAND_BUFFER_USAGE_ONE_TIME_SUBMIT_BIT,
    };
    VkResult r = p->BeginCommandBuffer(cmd, &begin);
    if (r != VK_SUCCESS) {
        vk_err(err, errlen, "cannot record the scaling (Vulkan error %d)", (int)r);
        return -1;
    }
    // What the picture held is not needed, once the renderer's last draw
    // from it (an earlier submission on this queue) is done.
    VkImageMemoryBarrier before = barrier(s->image[out], VK_IMAGE_LAYOUT_UNDEFINED,
                                          VK_IMAGE_LAYOUT_GENERAL, 0, VK_ACCESS_SHADER_WRITE_BIT);
    p->CmdPipelineBarrier(cmd, VK_PIPELINE_STAGE_FRAGMENT_SHADER_BIT,
                          VK_PIPELINE_STAGE_COMPUTE_SHADER_BIT, 0, 0, NULL, 0, NULL, 1, &before);
    struct scale_params params = {
        .size = {(float)width, (float)height},
        .yuv = (uint32_t)yuv,
    };
    memcpy(params.matrix, matrix, sizeof params.matrix);
    p->CmdBindPipeline(cmd, VK_PIPELINE_BIND_POINT_COMPUTE, s->pipeline);
    p->CmdBindDescriptorSets(cmd, VK_PIPELINE_BIND_POINT_COMPUTE, s->pipeline_layout, 0, 1,
                             &s->set[out], 0, NULL);
    p->CmdPushConstants(cmd, s->pipeline_layout, VK_SHADER_STAGE_COMPUTE_BIT, 0, sizeof params,
                        &params);
    p->CmdDispatch(cmd, (uint32_t)(out_w + 15) / 16, (uint32_t)(out_h + 15) / 16, 1);
    VkImageMemoryBarrier after =
        barrier(s->image[out], VK_IMAGE_LAYOUT_GENERAL, VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL,
                VK_ACCESS_SHADER_WRITE_BIT, VK_ACCESS_SHADER_READ_BIT);
    p->CmdPipelineBarrier(cmd, VK_PIPELINE_STAGE_COMPUTE_SHADER_BIT,
                          VK_PIPELINE_STAGE_FRAGMENT_SHADER_BIT, 0, 0, NULL, 0, NULL, 1, &after);
    r = p->EndCommandBuffer(cmd);
    VkSubmitInfo submit = {
        .sType = VK_STRUCTURE_TYPE_SUBMIT_INFO,
        .commandBufferCount = 1,
        .pCommandBuffers = &cmd,
    };
    if (r == VK_SUCCESS) r = p->QueueSubmit(p->queue, 1, &submit, s->fence[out]);
    if (r != VK_SUCCESS) {
        vk_err(err, errlen, "cannot submit the scaling (Vulkan error %d)", (int)r);
        return -1;
    }
    r = p->WaitForFences(p->dev, 1, &s->fence[out], VK_TRUE, 1000000000ull);
    p->ResetFences(p->dev, 1, &s->fence[out]);
    if (r != VK_SUCCESS) {
        vk_err(err, errlen, "the scaling did not finish (Vulkan error %d)", (int)r);
        return -1;
    }
    s->next = (out + 1) % PICTURES;
    return out;
}

#else // no Vulkan headers at build time

int pace_vk_info(AVBufferRef *device, struct pace_vk_info *out) {
    (void)device;
    (void)out;
    return 0;
}

void pace_vk_presenter_free(struct pace_vk_presenter *p) { (void)p; }

struct pace_vk_presenter *pace_vk_presenter_new(AVBufferRef *device, char *err, size_t errlen) {
    (void)device;
    vk_err(err, errlen, "this build has no Vulkan presenter");
    return NULL;
}

int pace_vk_presenter_take(struct pace_vk_presenter *p, AVFrame *frame, const float matrix[12],
                            uint64_t images[2], int *remade, int *rgba, char *err, size_t errlen) {
    (void)p;
    (void)frame;
    (void)matrix;
    (void)images;
    (void)remade;
    (void)rgba;
    vk_err(err, errlen, "this build has no Vulkan presenter");
    return -1;
}

int pace_vk_presenter_scale(struct pace_vk_presenter *p, int index, int width, int height,
                             int out_w, int out_h, const float matrix[12], uint64_t images[2],
                             int *remade, char *err, size_t errlen) {
    (void)p;
    (void)index;
    (void)width;
    (void)height;
    (void)out_w;
    (void)out_h;
    (void)matrix;
    (void)images;
    *remade = 0;
    vk_err(err, errlen, "this build has no Vulkan presenter");
    return -1;
}

#endif
