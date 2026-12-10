import type { ProviderModelCapability$options, TextModelProtocol$options, ThinkingEffortLevel$options, UpstreamProtocol$options } from "$houdini/graphql/enums";
const artifact = {
    "name": "IntegratedModelAdd",
    "kind": "HoudiniMutation",
    "hash": "e4afb109ac3cde98d907b623fd30f08813a651e97f170c2e05fc212af120baa9",
    "raw": `mutation IntegratedModelAdd($catalogKey: ID!, $protocol: TextModelProtocol!, $providerId: ID!) {
    integratedModelAdd(providerId: $providerId, catalogKey: $catalogKey, protocol: $protocol) {
        node {
            enabled
            id
            catalog {
                catalogKey
                headerNames
                bodyDefaults {
                    key
                    value
                    __typename
                }
                name
                capabilities
                inputPrice
                outputPrice
                cachedPrice
                protocol
                path
                contextTokens
                text {
                    input {
                        configuration {
                            maxTokens
                            __typename
                        }
                        __typename
                    }
                    output {
                        configuration {
                            maxTokens
                            thinking {
                                configuration {
                                    effortMapping {
                                        level
                                        value
                                        __typename
                                    }
                                    __typename
                                }
                                __typename
                            }
                            __typename
                        }
                        __typename
                    }
                    __typename
                }
                __typename
            }
            __typename
        }
        __typename
    }
}
`,

    "rootType": "Mutation",
    "stripVariables": [] as Array<string>,

    "selection": {
        "fields": {
            "integratedModelAdd": {
                "type": "IntegratedModelPayload",
                "keyRaw": "integratedModelAdd(providerId: $providerId, catalogKey: $catalogKey, protocol: $protocol)",

                "selection": {
                    "fields": {
                        "node": {
                            "type": "IntegratedModel",
                            "keyRaw": "node",

                            "selection": {
                                "fields": {
                                    "enabled": {
                                        "type": "Boolean",
                                        "keyRaw": "enabled",
                                        "visible": true,
                                    },

                                    "id": {
                                        "type": "ID",
                                        "keyRaw": "id",
                                        "visible": true,
                                    },

                                    "catalog": {
                                        "type": "IntegratedModelCatalog",
                                        "keyRaw": "catalog",

                                        "selection": {
                                            "fields": {
                                                "catalogKey": {
                                                    "type": "String",
                                                    "keyRaw": "catalogKey",
                                                    "visible": true,
                                                },

                                                "headerNames": {
                                                    "type": "String",
                                                    "keyRaw": "headerNames",
                                                    "visible": true,
                                                },

                                                "bodyDefaults": {
                                                    "type": "ConfigurationEntry",
                                                    "keyRaw": "bodyDefaults",

                                                    "selection": {
                                                        "fields": {
                                                            "key": {
                                                                "type": "String",
                                                                "keyRaw": "key",
                                                                "visible": true,
                                                            },

                                                            "value": {
                                                                "type": "String",
                                                                "keyRaw": "value",
                                                                "visible": true,
                                                            },

                                                            "__typename": {
                                                                "type": "String",
                                                                "keyRaw": "__typename",
                                                            },
                                                        },
                                                    },

                                                    "visible": true,
                                                },

                                                "name": {
                                                    "type": "String",
                                                    "keyRaw": "name",
                                                    "visible": true,
                                                },

                                                "capabilities": {
                                                    "type": "ProviderModelCapability",
                                                    "keyRaw": "capabilities",
                                                    "visible": true,
                                                },

                                                "inputPrice": {
                                                    "type": "String",
                                                    "keyRaw": "inputPrice",
                                                    "nullable": true,
                                                    "visible": true,
                                                },

                                                "outputPrice": {
                                                    "type": "String",
                                                    "keyRaw": "outputPrice",
                                                    "nullable": true,
                                                    "visible": true,
                                                },

                                                "cachedPrice": {
                                                    "type": "String",
                                                    "keyRaw": "cachedPrice",
                                                    "nullable": true,
                                                    "visible": true,
                                                },

                                                "protocol": {
                                                    "type": "UpstreamProtocol",
                                                    "keyRaw": "protocol",
                                                    "nullable": true,
                                                    "visible": true,
                                                },

                                                "path": {
                                                    "type": "String",
                                                    "keyRaw": "path",
                                                    "nullable": true,
                                                    "visible": true,
                                                },

                                                "contextTokens": {
                                                    "type": "ContextTokens",
                                                    "keyRaw": "contextTokens",
                                                    "nullable": true,
                                                    "visible": true,
                                                },

                                                "text": {
                                                    "type": "TextCapabilities",
                                                    "keyRaw": "text",

                                                    "selection": {
                                                        "fields": {
                                                            "input": {
                                                                "type": "TextInputSupport",
                                                                "keyRaw": "input",

                                                                "selection": {
                                                                    "fields": {
                                                                        "configuration": {
                                                                            "type": "TextInputConfiguration",
                                                                            "keyRaw": "configuration",
                                                                            "nullable": true,

                                                                            "selection": {
                                                                                "fields": {
                                                                                    "maxTokens": {
                                                                                        "type": "Float",
                                                                                        "keyRaw": "maxTokens",
                                                                                        "nullable": true,
                                                                                        "visible": true,
                                                                                    },

                                                                                    "__typename": {
                                                                                        "type": "String",
                                                                                        "keyRaw": "__typename",
                                                                                    },
                                                                                },
                                                                            },

                                                                            "visible": true,
                                                                        },

                                                                        "__typename": {
                                                                            "type": "String",
                                                                            "keyRaw": "__typename",
                                                                        },
                                                                    },
                                                                },

                                                                "visible": true,
                                                            },

                                                            "output": {
                                                                "type": "TextGenerationSupport",
                                                                "keyRaw": "output",

                                                                "selection": {
                                                                    "fields": {
                                                                        "configuration": {
                                                                            "type": "TextGenerationConfiguration",
                                                                            "keyRaw": "configuration",
                                                                            "nullable": true,

                                                                            "selection": {
                                                                                "fields": {
                                                                                    "maxTokens": {
                                                                                        "type": "Float",
                                                                                        "keyRaw": "maxTokens",
                                                                                        "nullable": true,
                                                                                        "visible": true,
                                                                                    },

                                                                                    "thinking": {
                                                                                        "type": "ThinkingSupport",
                                                                                        "keyRaw": "thinking",

                                                                                        "selection": {
                                                                                            "fields": {
                                                                                                "configuration": {
                                                                                                    "type": "ThinkingConfiguration",
                                                                                                    "keyRaw": "configuration",
                                                                                                    "nullable": true,

                                                                                                    "selection": {
                                                                                                        "fields": {
                                                                                                            "effortMapping": {
                                                                                                                "type": "ThinkingEffort",
                                                                                                                "keyRaw": "effortMapping",

                                                                                                                "selection": {
                                                                                                                    "fields": {
                                                                                                                        "level": {
                                                                                                                            "type": "ThinkingEffortLevel",
                                                                                                                            "keyRaw": "level",
                                                                                                                            "visible": true,
                                                                                                                        },

                                                                                                                        "value": {
                                                                                                                            "type": "String",
                                                                                                                            "keyRaw": "value",
                                                                                                                            "visible": true,
                                                                                                                        },

                                                                                                                        "__typename": {
                                                                                                                            "type": "String",
                                                                                                                            "keyRaw": "__typename",
                                                                                                                        },
                                                                                                                    },
                                                                                                                },

                                                                                                                "visible": true,
                                                                                                            },

                                                                                                            "__typename": {
                                                                                                                "type": "String",
                                                                                                                "keyRaw": "__typename",
                                                                                                            },
                                                                                                        },
                                                                                                    },

                                                                                                    "visible": true,
                                                                                                },

                                                                                                "__typename": {
                                                                                                    "type": "String",
                                                                                                    "keyRaw": "__typename",
                                                                                                },
                                                                                            },
                                                                                        },

                                                                                        "visible": true,
                                                                                    },

                                                                                    "__typename": {
                                                                                        "type": "String",
                                                                                        "keyRaw": "__typename",
                                                                                    },
                                                                                },
                                                                            },

                                                                            "visible": true,
                                                                        },

                                                                        "__typename": {
                                                                            "type": "String",
                                                                            "keyRaw": "__typename",
                                                                        },
                                                                    },
                                                                },

                                                                "visible": true,
                                                            },

                                                            "__typename": {
                                                                "type": "String",
                                                                "keyRaw": "__typename",
                                                            },
                                                        },
                                                    },

                                                    "visible": true,
                                                },

                                                "__typename": {
                                                    "type": "String",
                                                    "keyRaw": "__typename",
                                                },
                                            },
                                        },

                                        "visible": true,
                                    },

                                    "__typename": {
                                        "type": "String",
                                        "keyRaw": "__typename",
                                    },
                                },
                            },

                            "visible": true,
                        },

                        "__typename": {
                            "type": "String",
                            "keyRaw": "__typename",
                        },
                    },
                },

                "visible": true,
            },
        },
    },

    "pluginData": {},

    "input": {
        "fields": {
            "providerId": "ID",
            "catalogKey": "ID",
            "protocol": "TextModelProtocol",
        },

        "types": {},

        "defaults": {},

        "runtimeScalars": {},
    },

} as const

export default artifact

export type IntegratedModelAdd = {
	readonly "input": IntegratedModelAdd$input;
	readonly "result": IntegratedModelAdd$result;
};

export type IntegratedModelAdd$result = {
	readonly integratedModelAdd: {
		readonly node: {
			readonly enabled: boolean;
			readonly id: string;
			readonly catalog: {
				readonly catalogKey: string;
				readonly headerNames: (string)[];
				readonly bodyDefaults: ({
					readonly key: string;
					readonly value: string;
				})[];
				readonly name: string;
				readonly capabilities: (ProviderModelCapability$options)[];
				readonly inputPrice: string | null;
				readonly outputPrice: string | null;
				readonly cachedPrice: string | null;
				readonly protocol: UpstreamProtocol$options | null;
				readonly path: string | null;
				readonly contextTokens: number | null;
				readonly text: {
					readonly input: {
						readonly configuration: {
							readonly maxTokens: number | null;
						} | null;
					};
					readonly output: {
						readonly configuration: {
							readonly maxTokens: number | null;
							readonly thinking: {
								readonly configuration: {
									readonly effortMapping: ({
										readonly level: ThinkingEffortLevel$options;
										readonly value: string;
									})[];
								} | null;
							};
						} | null;
					};
				};
			};
		};
	};
};

export type IntegratedModelAdd$input = {
	providerId: string;
	catalogKey: string;
	protocol: TextModelProtocol$options;
};

export type IntegratedModelAdd$optimistic = {
	readonly integratedModelAdd?: {
		readonly node?: {
			readonly enabled?: boolean;
			readonly id?: string;
			readonly catalog?: {
				readonly catalogKey?: string;
				readonly headerNames?: (string)[];
				readonly bodyDefaults?: ({
					readonly key?: string;
					readonly value?: string;
				})[];
				readonly name?: string;
				readonly capabilities?: (ProviderModelCapability$options)[];
				readonly inputPrice?: string | null;
				readonly outputPrice?: string | null;
				readonly cachedPrice?: string | null;
				readonly protocol?: UpstreamProtocol$options | null;
				readonly path?: string | null;
				readonly contextTokens?: number | null;
				readonly text?: {
					readonly input?: {
						readonly configuration?: {
							readonly maxTokens?: number | null;
						} | null;
					};
					readonly output?: {
						readonly configuration?: {
							readonly maxTokens?: number | null;
							readonly thinking?: {
								readonly configuration?: {
									readonly effortMapping?: ({
										readonly level?: ThinkingEffortLevel$options;
										readonly value?: string;
									})[];
								} | null;
							};
						} | null;
					};
				};
			};
		};
	};
};

export type IntegratedModelAdd$unmasked = {
	readonly integratedModelAdd: {
		readonly node: {
			readonly enabled: boolean;
			readonly id: string;
			readonly catalog: {
				readonly catalogKey: string;
				readonly headerNames: (string)[];
				readonly bodyDefaults: ({
					readonly key: string;
					readonly value: string;
					readonly __typename: "ConfigurationEntry";
				})[];
				readonly name: string;
				readonly capabilities: (ProviderModelCapability$options)[];
				readonly inputPrice: string | null;
				readonly outputPrice: string | null;
				readonly cachedPrice: string | null;
				readonly protocol: UpstreamProtocol$options | null;
				readonly path: string | null;
				readonly contextTokens: number | null;
				readonly text: {
					readonly input: {
						readonly configuration: {
							readonly maxTokens: number | null;
							readonly __typename: "TextInputConfiguration";
						} | null;
						readonly __typename: "TextInputSupport";
					};
					readonly output: {
						readonly configuration: {
							readonly maxTokens: number | null;
							readonly thinking: {
								readonly configuration: {
									readonly effortMapping: ({
										readonly level: ThinkingEffortLevel$options;
										readonly value: string;
										readonly __typename: "ThinkingEffort";
									})[];
									readonly __typename: "ThinkingConfiguration";
								} | null;
								readonly __typename: "ThinkingSupport";
							};
							readonly __typename: "TextGenerationConfiguration";
						} | null;
						readonly __typename: "TextGenerationSupport";
					};
					readonly __typename: "TextCapabilities";
				};
				readonly __typename: "IntegratedModelCatalog";
			};
			readonly __typename: "IntegratedModel";
		};
		readonly __typename: "IntegratedModelPayload";
	};
};

export type IntegratedModelAdd$artifact = typeof artifact

"HoudiniHash=e4afb109ac3cde98d907b623fd30f08813a651e97f170c2e05fc212af120baa9"
