<script lang="ts">
  import { DisabledTooltip } from '../../../components/feedback'
  import { PermissionRequest, usePermission } from '../../../components/permission'

  import { FormError } from '../../../components/form'
  import { Button } from '../../../components/buttons'

  import { ProviderFieldsConstraints, ProviderHeaderConstraints } from '@compallm/contract/provider'
  import EyeIcon from 'phosphor-svelte/lib/EyeIcon'
  import EyeSlashIcon from 'phosphor-svelte/lib/EyeSlashIcon'

  import { SectionSurface } from '../../../components/surfaces'
  import { FormField } from '../../../components/form-field'

  import { KeyValueEditor } from '../../../components/key-value-editor'
  import { FieldHelp } from '../../../components/feedback'

  import { acceptsHeaderInput } from './validation'
  import { untrack } from 'svelte'

  import { readStore } from '../../page-state.svelte'
  import { getCreateProviderController } from '../../../context'

  const __provider = getCreateProviderController()
  let keyVisible = $state(false)
  let replacing = $state(false)
  const controller = untrack(() => getCreateProviderController())
  let editing = $derived(readStore(__provider.store, (state) => state.intent === 'edit'))
  let preview = $derived(readStore(__provider.store, (state) => state.templatePreview))
  let submitting = $derived(readStore(__provider.store, (state) => state.submitting))
  let providerId = $derived(readStore(__provider.store, (state) => state.savedProvider?.id))
  const edit = usePermission(() => ({
    actions: ['provider.configuration.update'],
    resource: { type: 'Provider', id: providerId },
    enabled: editing && !!providerId,
  }))
  let loading = $derived(readStore(__provider.store, (s) => s.providerLoading && !s.providerLoaded))
  let readOnly = $derived(readStore(__provider.store, (state) => state.readOnly))
  let busy = $derived(!!readOnly || submitting || !!loading || (editing && !edit.allowed))
</script>

<SectionSurface class="grid min-w-0 gap-4">
  <fieldset disabled={busy} class="grid min-w-0 gap-4">
    <FormField.Root>
      <FormField.Label>Integration name</FormField.Label>
      <FormField.Input name="name" required />
      <FormError name="name" />
    </FormField.Root>
    <FormField.Root>
      <FormField.Label>Base URL</FormField.Label><FormField.Input
        name="baseUrl"
        type="url"
        required
        autocapitalize="none"
        spellcheck={false}
        placeholder="https://api.example.com/v1"
      ></FormField.Input><FormError name="baseUrl"></FormError>
    </FormField.Root>
  </fieldset>
  {#if !readOnly}<FormField.Root>
      <div class="flex items-center gap-1">
        <FormField.Label>API key</FormField.Label><FieldHelp label="About API keys">
          An API key is a secret credential from your provider that lets Compallm send requests to its models on your behalf.
          Create one in your provider’s dashboard and keep it private. Up to {ProviderFieldsConstraints.apiKey.maxLength} characters,
          without whitespace. When editing, leave this field empty to keep the current key.
        </FieldHelp>
      </div>
      <div class="relative min-w-0">
        <PermissionRequest
          actions={[editing ? 'provider.credential.replace' : 'provider.create']}
          resource={editing ? { type: 'Provider', id: providerId } : undefined}
          enabled={!editing || !!providerId}
        >
          {#snippet children(allowed)}<DisabledTooltip
              disabled={!allowed && !preview}
              reason="You do not have permission to perform this action."
            >
              <FormField.Input
                disabled={replacing || (!allowed && !preview) || (!editing && busy)}
                type={keyVisible ? 'text' : 'password'}
                class="pr-9"
                autocomplete="off"
                required={!editing}
                autocapitalize="none"
                spellcheck={false}
                name="apiKey"
                placeholder={editing ? 'Leave empty to keep current key' : 'Enter your API key'}
              ></FormField.Input>
            </DisabledTooltip>{/snippet}
        </PermissionRequest><FormError name="apiKey"></FormError><button
          type="button"
          aria-label={keyVisible ? 'Hide API key' : 'Show API key'}
          aria-pressed={keyVisible}
          class={`
absolute inset-y-0 right-0 flex w-8 items-center justify-center rounded-lg text-muted-foreground
hover:text-foreground focus-visible:outline-muted-foreground
`}
          onclick={() => (keyVisible = ((visible) => !visible)(keyVisible))}
        >
          {#if keyVisible}<EyeSlashIcon aria-hidden="true" class="size-4"></EyeSlashIcon>{:else}<EyeIcon
              aria-hidden="true"
              class="size-4"
            ></EyeIcon>{/if}
        </button>
        {#if editing && controller.onReplaceKey}
          <PermissionRequest actions={['provider.credential.replace']} resource={{ type: 'Provider', id: providerId }}>
            {#snippet children(allowed)}
              <Button
                type="button"
                disabled={!allowed || replacing || !controller.store.form.get('apiKey')}
                onclick={async () => {
                  if (replacing) return
                  replacing = true
                  try {
                    if (await controller.onReplaceKey?.(String(controller.store.form.get('apiKey') ?? '')))
                      controller.store.form.set('apiKey', '')
                  } finally {
                    replacing = false
                  }
                }}
              >
                Replace API key
              </Button>
            {/snippet}
          </PermissionRequest>
        {/if}
      </div>
    </FormField.Root>{:else}{/if}
  <KeyValueEditor.Root
    name="headers"
    acceptEntry={acceptsHeaderInput}
    keyMaxLength={ProviderHeaderConstraints.key.maxLength}
    disabled={busy || !controller.onHeadersChanged}
  >
    <KeyValueEditor.Disclosure>Headers</KeyValueEditor.Disclosure>
  </KeyValueEditor.Root><FormError name="headers"></FormError><FormError name="models"></FormError>
</SectionSurface>
