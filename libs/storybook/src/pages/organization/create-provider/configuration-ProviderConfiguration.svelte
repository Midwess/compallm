<script lang="ts">
  import { LoadingRegion, Skeleton } from '../../../components/loading'
  import { ProviderIcon } from '../../../components/provider-icons'
  import { ModelSaveStatus } from './model-settings'
  import { providerPageLayout } from './layout'
  import { CatalogStatus } from './catalog-status'

  import { DisabledTooltip } from '../../../components/feedback'
  import { usePermission } from '../../../components/permission'

  import { Form } from '../../../components/form'

  import { FormSection } from '../../../components/form-section'

  import { Button } from '../../../components/buttons'

  import { Toast } from '../../../components/feedback'
  import { ProviderModels } from './model-table'

  import { untrack } from 'svelte'

  import { readStore } from '../../page-state.svelte'
  import { getCreateProviderController } from '../../../context'
  import { ConnectionFields, TestConnection } from './configuration'

  const __provider = getCreateProviderController()
  const controller = untrack(() => getCreateProviderController())
  let intent = $derived(readStore(__provider.store, (state) => state.intent))
  let name = $derived(readStore(__provider.store, (state) => state.providerName || state.name))
  let providerKey = $derived(readStore(__provider.store, (state) => state.selectedProviderId))
  let avatarUrl = $derived(readStore(__provider.store, (state) => state.avatarUrl))
  let readOnly = $derived(readStore(__provider.store, (state) => state.readOnly))
  const create = usePermission(() => ({
    actions: ['provider.create', 'provider.read'],
    enabled: !!controller.store.getState().creationEnabled,
  }))
  let submitting = $derived(readStore(__provider.store, (state) => state.submitting))
  let providerId = $derived(readStore(__provider.store, (state) => state.savedProvider?.id))
  const edit = usePermission(() => ({
    actions: ['provider.configuration.update'],
    resource: { type: 'Provider', id: providerId },
    enabled: intent === 'edit' && !!providerId,
  }))
  let loading = $derived(readStore(__provider.store, (s) => s.providerLoading && !s.providerLoaded))
  let busy = $derived(!!readOnly || submitting || !!loading || (intent === 'edit' && !edit.allowed))
  let error = $derived(readStore(__provider.store, (state) => state.error))
  let form = $derived(controller.store.form)
  let templatePreview = $derived(readStore(__provider.store, (state) => state.templatePreview))
  let creationEnabled = $derived(readStore(__provider.store, (state) => state.creationEnabled))
  let ready = $derived(readStore(__provider.store, (state) => !state.templatePreview || !!state.providerLoaded))
</script>

<Form.Root model={form} class={`${providerPageLayout} gap-6`}>
  <div class="grid gap-1 px-4">
    <h2 class="flex min-w-0 items-center gap-3 text-2xl font-medium">
      {#if loading && !name}
        <Skeleton loading><span class="block h-8 w-40"></span></Skeleton>
        <span class="sr-only">Provider configuration</span>
      {:else}
        <ProviderIcon provider={providerKey ?? name} logoPath={avatarUrl ?? undefined} class="size-[1.05em]" />
        <span class="min-w-0 wrap-anywhere">{name || 'Provider configuration'}</span>
      {/if}
    </h2>
    {#if intent === 'edit' && controller.onReplaceKey && edit.allowed && ready}<ModelSaveStatus {form} />{/if}
    {#if creationEnabled}<p class="text-xsm text-muted-foreground">
        Connection and model settings are saved when you add the provider.
      </p>{:else}{/if}
  </div>
  {#if templatePreview}<CatalogStatus></CatalogStatus>{:else}{/if}{#if intent === 'edit' && !edit.allowed && !readOnly}<p
      class="text-xs text-muted-foreground"
    >
      You do not have permission to edit this provider configuration.
    </p>{:else}{/if}<LoadingRegion
    class="contents"
    {ready}
    pending={loading}
    controller={controller.loading?.provider}
    label="Loading provider configuration"
  >
    <fieldset disabled={!!loading || submitting} class="contents">
      <FormSection.Root>
        <FormSection.Marker>1</FormSection.Marker><FormSection.Heading>Connection</FormSection.Heading><ConnectionFields
        ></ConnectionFields>
      </FormSection.Root><FormSection.Root>
        <FormSection.Marker>2</FormSection.Marker><FormSection.Heading>
          {#if templatePreview}Available models{:else}Enabled models{/if}
        </FormSection.Heading><ProviderModels></ProviderModels>
      </FormSection.Root>{#if !templatePreview && !readOnly}<FormSection.Root>
          <FormSection.Marker>3</FormSection.Marker><FormSection.Heading>Test connection</FormSection.Heading><TestConnection
          ></TestConnection>
        </FormSection.Root>{:else}{/if}{#if error}<div class="fixed right-6 bottom-6 z-50">
          <Toast tone="error" message={error} onDismiss={() => controller.store.setState({ error: null })}></Toast>
        </div>{:else}{/if}{#if !readOnly && (!templatePreview || creationEnabled) && !(intent === 'edit' && controller.onReplaceKey)}<div
          class="flex justify-end gap-2"
        >
          {#if intent !== 'create' || creationEnabled}<Button
              class="h-7 px-4 text-xs"
              disabled={busy}
              onclick={controller.onCancelProvider}
            >
              Cancel
            </Button>{:else}{/if}<DisabledTooltip
            disabled={!!creationEnabled && !create.allowed}
            reason="You need permission to create and view providers."
          >
            <Button
              type="submit"
              variant="primary"
              class="h-7 px-4 text-xs"
              disabled={busy || (creationEnabled && !create.allowed)}
              loading={busy}
            >
              {#if intent === 'edit'}Save changes{:else}Add provider{/if}
            </Button>
          </DisabledTooltip>
        </div>{:else}{/if}
    </fieldset>
  </LoadingRegion>
</Form.Root>
